use crate::project::Media;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Youtube,
    Linkedin,
    X,
    Tiktok,
    Instagram,
    Facebook,
    Vimeo,
}
impl Platform {
    pub fn composer(self) -> &'static str {
        match self {
            Self::Youtube => "https://studio.youtube.com/",
            Self::Linkedin => "https://www.linkedin.com/feed/?shareActive=true",
            Self::X => "https://x.com/compose/post",
            Self::Tiktok => "https://www.tiktok.com/tiktokstudio/upload",
            Self::Instagram => "https://www.instagram.com/",
            Self::Facebook => "https://business.facebook.com/latest/content_calendar",
            Self::Vimeo => "https://vimeo.com/upload",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Private,
    Unlisted,
    Public,
    Connections,
    Followers,
    Mutuals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct YoutubeChoices {
    pub made_for_kids: bool,
    pub contains_synthetic_media: bool,
    pub notify_subscribers: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub platform: Platform,
    /// The official channel/member/account identifier shown on the review card.
    pub account: String,
    pub video: String,
    pub title: String,
    pub caption: String,
    pub visibility: Visibility,
    pub youtube: Option<YoutubeChoices>,
}

pub(crate) fn identifier(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// Use the desktop member composer's duration limit for both LinkedIn workflows.
pub fn check_linkedin_duration(seconds: f64) -> Result<()> {
    ensure!(
        (3.0..=900.0).contains(&seconds),
        "LinkedIn desktop posts accept videos from 3 seconds to 15 minutes. This video is {seconds:.3} seconds."
    );
    Ok(())
}

/// Reelwright's shared export profile caps desktop and API variants at 500 MB (decimal).
pub fn check_linkedin_size(bytes: u64) -> Result<()> {
    ensure!(
        (75_000..=500_000_000).contains(&bytes),
        "Reelwright prepares LinkedIn videos from 75 KB to 500 MB. The prepared video is {bytes} bytes."
    );
    Ok(())
}
/// Instagram's documented Reels duration: 3 seconds to 15 minutes.
pub fn check_instagram_duration(seconds: f64) -> Result<()> {
    ensure!(
        (3.0..=900.0).contains(&seconds),
        "Instagram Reels must be 3 seconds to 15 minutes long. This video is {seconds:.3} seconds."
    );
    Ok(())
}

/// Instagram's documented Reels file size cap is 300 MB.
pub fn check_instagram_size(bytes: u64) -> Result<()> {
    ensure!(
        (1..=300_000_000).contains(&bytes),
        "Instagram Reels can be at most 300 MB. The prepared video is {bytes} bytes."
    );
    Ok(())
}
impl Draft {
    pub fn validate(&self) -> Result<()> {
        ensure!(identifier(&self.account), "invalid account identifier");
        ensure!(
            !self.title.trim().is_empty()
                && self.title.chars().count() <= 100
                && self.caption.len() <= 5000,
            "invalid title or caption length"
        );
        ensure!(
            !self.title.chars().any(char::is_control)
                && !self
                    .caption
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n')),
            "invalid control characters in caption or title"
        );
        ensure!(
            (self.platform == Platform::Youtube) == self.youtube.is_some(),
            "explicit YouTube audience, disclosure and subscriber choices are required only for YouTube"
        );
        match self.platform {
            Platform::Youtube => ensure!(
                matches!(
                    self.visibility,
                    Visibility::Private | Visibility::Unlisted | Visibility::Public
                ) && !self.title.contains(['<', '>'])
                    && !self.caption.contains(['<', '>']),
                "invalid YouTube visibility or metadata"
            ),
            Platform::Linkedin => ensure!(
                matches!(
                    self.visibility,
                    Visibility::Public | Visibility::Connections
                ) && self.caption.chars().count() <= 3000,
                "invalid LinkedIn visibility or commentary"
            ),
            // Documented caption limits: 2,200 characters, 30 hashtags, 20 @ tags.
            Platform::Instagram => ensure!(
                self.visibility == Visibility::Public
                    && self.caption.chars().count() <= 2200
                    && self.caption.matches('#').count() <= 30
                    && self.caption.matches('@').count() <= 20,
                "Instagram captions allow 2,200 characters, 30 hashtags and 20 @ tags, and posts follow the account's own privacy"
            ),
            _ => (),
        }
        Ok(())
    }
}

/// Native connected-account metadata. The host obtains these values from its
/// approved registration and verified OAuth grant, never from a project or session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub platform: Platform,
    pub id: String,
    pub display: String,
    pub kind: AccountKind,
    pub application_approved: bool,
    pub scopes: Vec<String>,
    pub grant_expires_unix: i64,
    /// Host's full per-post estimate (including media calls), in USD millionths.
    pub price_usd_micros: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Channel,
    Member,
    Company,
    Creator,
    Personal,
    Business,
    Page,
}

impl Account {
    pub(crate) fn require_upload_access(&self, now: i64) -> Result<()> {
        let availability = self.api_availability(now);
        ensure!(
            availability != "reconnect_required",
            "Reconnect {} in Tools > Accounts before posting",
            if self.platform == Platform::Instagram { "Instagram" } else { "LinkedIn" }
        );
        ensure!(
            availability == "available",
            "account, grant, price or API availability changed; review again"
        );
        Ok(())
    }

    pub fn api_availability(&self, now: i64) -> &'static str {
        if !self.application_approved {
            return "application_access_required";
        }
        // Reserve time to upload and finalize the video while the grant is valid.
        if matches!(self.platform, Platform::Linkedin | Platform::Instagram)
            && self.grant_expires_unix <= now.saturating_add(15 * 60)
        {
            return "reconnect_required";
        }
        if self.grant_expires_unix <= now {
            return "sign_in_required";
        }
        let scope = |s: &str| self.scopes.iter().any(|v| v == s);
        match self.platform {
            Platform::Youtube
                if self.kind == AccountKind::Channel
                    && scope("https://www.googleapis.com/auth/youtube.upload")
                    && scope("https://www.googleapis.com/auth/youtube.readonly") =>
            {
                "available"
            }
            Platform::Linkedin
                if self.kind == AccountKind::Member
                    && scope("w_member_social")
                    && scope("openid")
                    && scope("profile") =>
            {
                "available"
            }
            Platform::Instagram
                if matches!(self.kind, AccountKind::Creator | AccountKind::Business)
                    && scope("instagram_business_basic")
                    && scope("instagram_business_content_publish") =>
            {
                "available"
            }
            Platform::X if self.price_usd_micros.is_none() => "price_quote_required",
            Platform::X => "paid_dispatch_disabled",
            Platform::Tiktok => "manual_until_creator_options_and_audit_are_verified",
            Platform::Instagram if self.kind == AccountKind::Personal => "manual_personal_account",
            Platform::Instagram | Platform::Facebook => {
                "manual_until_meta_product_approval_and_adapter"
            }
            Platform::Vimeo => "manual_until_upload_permission_and_adapter",
            _ => "account_type_or_scope_not_supported",
        }
    }
}
pub fn preview(project: &Path, draft: &Draft) -> Result<Value> {
    draft.validate()?;
    let media = Media::open(project, &draft.video)?;
    let route = match draft.platform {
        Platform::Youtube | Platform::Linkedin => {
            json!({"mode":"native_review","requires_connected_account":true})
        }
        Platform::X => {
            json!({"mode":"manual","paid_dispatch":false,"currency":"USD","price_checked":"2026-11-24",
            "standard_post_usd_micros":15000,"post_with_url_usd_micros":200000,"total_quote":null,
            "source":"https://docs.x.com/x-api/getting-started/pricing"})
        }
        Platform::Tiktok => {
            json!({"mode":"manual","direct_post_requires_creator_options":true,"unaudited_visibility":"SELF_ONLY","drafts_require_creator_completion":true})
        }
        Platform::Instagram => {
            json!({"mode":"manual","api_account_types":["business","creator"],"app_review_required":true})
        }
        Platform::Facebook => {
            json!({"mode":"manual","api_account_types":["page"],"app_review_required":true})
        }
        Platform::Vimeo => json!({"mode":"manual","upload_permission_required":true}),
    };
    Ok(
        json!({"status":"review_required","request":draft,"video_bytes":media.bytes,"sha256":media.sha256,"delivery":route,"official_composer":draft.platform.composer()}),
    )
}
