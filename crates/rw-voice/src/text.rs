//! Text frontend and prompt layout.
//!
//! Normalization follows what scripts/tts_ming.py actually runs (MingEngine.prepare_text):
//! pynini has no Windows wheel, so the production path is the fallback
//! `normalize_numbers` (inflect) + `normalize_text_kit`, plus two wrapper rules
//! (intra-word hyphen -> space, em/en dash -> ", "). Prompt layout follows
//! prompt_contract.build_input_ids (dense 0.5b dialect).
//!
//! Where this departs from the reference on purpose (the reference changes the figure;
//! none of these inputs occur in the films, whose scripts spell numbers out):
//! - a minus sign in front of a figure is kept: "-5" is "minus five" (reference: "five");
//! - a hyphen between two figures is a range: "3-5" is "three to five" (reference: "three minus five");
//! - a leading-dot decimal keeps its point: ".5" is "zero point five" (reference: "five");
//! - ordinals are ordinals: "21st" is "twenty first" (reference: "twenty one");
//! - one-letter units need their real case: "5 A" is amperes, "5 a day" is left alone
//!   (reference: "five amperes day");
//! - a figure before punctuation keeps the punctuation attached: "five." (reference: "five .").
//!
//! Still read the reference's way, and wrong for some inputs: dates and times ("11/24" is read
//! as a fraction, "3:30" as two numbers), years ("2026" is "two thousand twenty six"), phone
//! numbers, and symbols outside the reference's list (& + = @ # / *), which become a pause.

use anyhow::{Result, anyhow};
use regex::{Captures, Regex};
use tokenizers::Tokenizer;

pub const DEFAULT_PROMPT: &str = "Please generate speech based on the following description.\n";
pub const VISION_START: u32 = 151652;
pub const VISION_PAD: u32 = 151654;

pub fn tts_prompt(target_language: Option<&str>) -> String {
    match target_language {
        Some(l) => format!("{DEFAULT_PROMPT}Target language: {l}.\n"),
        None => DEFAULT_PROMPT.to_string(),
    }
}

/// Token ids and the speaker-pad row positions (prompt_contract.build_input_ids, dense).
/// Every piece is encoded separately and concatenated, exactly as the reference does.
pub fn build_input_ids(
    tok: &Tokenizer,
    prompt: &str,
    text: &str,
    num_speakers: usize,
    instruction: Option<&str>,
) -> Result<(Vec<u32>, Vec<usize>)> {
    let enc = |s: &str| -> Result<Vec<u32>> { Ok(tok.encode(s, false).map_err(|e| anyhow!("{e}"))?.get_ids().to_vec()) };
    let mut ids = Vec::new();
    ids.extend(enc("<|im_start|>system\nYou are a helpful assistant.<|im_end|>\n")?);
    ids.extend(enc("<|im_start|>user\n")?);
    ids.extend(enc(prompt)?);
    for i in 0..num_speakers {
        ids.extend(enc(&format!("  speaker_{}:", i + 1))?);
        ids.extend(enc("<|vision_start|>")?);
        ids.extend(enc("<|vision_pad|>")?);
        ids.extend(enc("<|vision_end|>\n")?);
    }
    let bgm = ["Genre: ", "Mood: ", "Instrument: ", "Theme: ", "Duration: "];
    if !bgm.iter().all(|m| text.contains(m)) {
        ids.extend(enc(" Text input:\n")?);
    }
    ids.extend(enc(text)?);
    ids.extend(enc("<|im_end|>\n")?);
    ids.extend(enc("<|im_start|>assistant\n")?);
    if let Some(ins) = instruction {
        ids.extend(enc(ins)?);
        ids.extend(enc("<|im_end|>")?);
    }
    ids.extend(enc("<audio>")?);
    let pos: Vec<usize> = ids.iter().enumerate().filter(|(_, t)| **t == VISION_START).map(|(i, _)| i + 1).collect();
    if pos.len() != num_speakers || pos.iter().any(|&p| ids[p] != VISION_PAD) {
        return Err(anyhow!("speaker slots do not match the prompt contract"));
    }
    Ok((ids, pos))
}

// ---------------------------------------------------------------------------
// Normalization
// ---------------------------------------------------------------------------

const TAGS: [&str; 14] = [
    "[Breathing]", "[Cough]", "[Sigh]", "[Laughter]", "[Surprise-ah]", "[Surprise-oh]", "[Dissatisfaction-hnn]",
    "[Uhm]", "[Confirmation-en]", "[Question-ei]", "[Question-ah]", "[Question-en]", "[Question-oh]", "[Question-huh]",
];

fn is_han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// MingEngine.prepare_text: add_period(preprocess(text).strip()) then normalize around tags.
pub fn prepare_text(text: &str) -> String {
    let t = add_period(preprocess(text).trim());
    protect_tags(&t)
}

fn preprocess(text: &str) -> String {
    let dbl = Regex::new(r"``(.+?)``").unwrap();
    let sgl = Regex::new(r"`(.+?)`").unwrap();
    let t = dbl.replace_all(text, "$1");
    let t = sgl.replace_all(&t, "$1");
    t.replace('`', "")
}

fn add_period(text: &str) -> String {
    let s = text.trim_end();
    let Some(last) = s.chars().last() else { return ".".into() };
    if "，,、;；".contains(last) {
        let mut out: String = s.chars().take(s.chars().count() - 1).collect();
        out.push(if s.chars().any(is_han) { '。' } else { '.' });
        return out;
    }
    if !last.is_alphanumeric() {
        return s.to_string();
    }
    let cjk = is_han(last) || ('\u{3400}'..='\u{4dbf}').contains(&last);
    format!("{s}{}", if cjk { '。' } else { '.' })
}

fn protect_tags(text: &str) -> String {
    let re = Regex::new(&TAGS.iter().map(|t| regex::escape(t)).collect::<Vec<_>>().join("|")).unwrap();
    if !re.is_match(text) {
        return norm_segment(text);
    }
    let mut out = String::new();
    let mut last = 0;
    let mut segs: Vec<(&str, Option<&str>)> = Vec::new();
    for m in re.find_iter(text) {
        segs.push((&text[last..m.start()], Some(m.as_str())));
        last = m.end();
    }
    segs.push((&text[last..], None));
    for (seg, tag) in segs {
        if !seg.trim().is_empty() {
            let lead = if seg.starts_with(char::is_whitespace) { " " } else { "" };
            let trail = if seg.ends_with(char::is_whitespace) { " " } else { "" };
            out.push_str(lead);
            out.push_str(norm_segment(seg).trim());
            out.push_str(trail);
        } else {
            out.push_str(seg);
        }
        if let Some(t) = tag {
            out.push_str(t);
        }
    }
    out
}

/// MingEngine._norm_segment (no FST available on Windows, as in production).
fn norm_segment(text: &str) -> String {
    let mut t = if text.chars().any(is_han) { text.to_string() } else { normalize_numbers(text) };
    // (?<=[A-Za-z0-9])-(?=[A-Za-z]) -> " "
    let chars: Vec<char> = t.chars().collect();
    t = chars
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            if c == '-' && i > 0 && chars[i - 1].is_ascii_alphanumeric() && chars.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic()) {
                ' '
            } else {
                c
            }
        })
        .collect();
    t = Regex::new(r"\s*[—–]\s*").unwrap().replace_all(&t, ", ").into_owned();
    t = normalize_text_kit(&t);
    if t.starts_with('，') || t.starts_with(',') {
        t = t.chars().skip(1).collect();
    }
    t.trim().to_string()
}

fn normalize_text_kit(text: &str) -> String {
    // fallback_replace_non_alnum
    let keep = |c: char| {
        is_han(c) || c.is_ascii_alphanumeric() || "，。！？；：、,.!?;: \u{2019}\u{2018}'\"()（）\u{201C}\u{201D}".contains(c)
    };
    let replaced: String = text.chars().map(|c| if keep(c) { c } else { '，' }).collect();
    let t = Regex::new("，+").unwrap().replace_all(&replaced, "，");
    let t = py_strip(&t);
    let t = if t.chars().any(|c| ('\u{4e00}'..='\u{9fa5}').contains(&c)) {
        // chinese_punc_en2cn: Chinese text is out of scope for this spike (English voices only).
        t
    } else {
        // clean_text_formatting
        let lead = Regex::new(r"^[，。！？；：、…\.!?\-—]+").unwrap();
        py_strip(&lead.replace(&t, " "))
    };
    py_strip(&Regex::new(r"\s+").unwrap().replace_all(&t, " "))
}

fn py_strip(s: &str) -> String {
    s.trim().to_string()
}

// ---- numbers (frontend/number_en.py, inflect.number_to_words with andword="") ----

const ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const SCALES: [&str; 7] = ["", "thousand", "million", "billion", "trillion", "quadrillion", "quintillion"];

fn below_hundred(n: u64) -> String {
    if n < 20 {
        ONES[n as usize].to_string()
    } else if n % 10 == 0 {
        TENS[(n / 10) as usize].to_string()
    } else {
        format!("{}-{}", TENS[(n / 10) as usize], ONES[(n % 10) as usize])
    }
}

fn below_thousand(n: u64, and: bool) -> String {
    match (n / 100, n % 100) {
        (0, r) => below_hundred(r),
        (h, 0) => format!("{} hundred", ONES[h as usize]),
        (h, r) => format!("{} hundred {}{}", ONES[h as usize], if and { "and " } else { "" }, below_hundred(r)),
    }
}

/// inflect number_to_words(n, andword=""): groups joined by ", ", a final group below 100 joined by a space.
pub fn number_to_words(n: u64) -> String {
    number_words(n, false)
}

/// inflect number_to_words(n) with its default andword="and" (used for ordinals, fractions, versions).
pub fn number_to_words_and(n: u64) -> String {
    number_words(n, true)
}

fn number_words(n: u64, and: bool) -> String {
    if n == 0 {
        return "zero".into();
    }
    let mut groups = Vec::new();
    let mut m = n;
    while m > 0 {
        groups.push(m % 1000);
        m /= 1000;
    }
    let mut parts: Vec<(String, u64)> = Vec::new();
    for (i, &g) in groups.iter().enumerate().rev() {
        if g == 0 {
            continue;
        }
        let w = below_thousand(g, and);
        parts.push((if i == 0 { w } else { format!("{w} {}", SCALES[i]) }, if i == 0 { g } else { 1000 }));
    }
    let mut out = String::new();
    for (i, (w, g)) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(if *g < 100 { if and { " and " } else { " " } } else { ", " });
        }
        out.push_str(w);
    }
    out
}

fn ordinal_word(words: &str) -> String {
    // inflect.ordinal on a spelled-out number: change the last word.
    let (head, last) = match words.rfind([' ', '-']) {
        Some(i) => (&words[..=i], &words[i + 1..]),
        None => ("", words),
    };
    let irregular = [
        ("one", "first"), ("two", "second"), ("three", "third"), ("five", "fifth"), ("eight", "eighth"),
        ("nine", "ninth"), ("twelve", "twelfth"),
    ];
    let o = if let Some((_, o)) = irregular.iter().find(|(c, _)| *c == last) {
        o.to_string()
    } else if let Some(stem) = last.strip_suffix('y') {
        format!("{stem}ieth")
    } else {
        format!("{last}th")
    };
    format!("{head}{o}")
}

fn spell_decimal(num: &str) -> Option<String> {
    let neg = num.starts_with('-');
    let clean = num.trim_start_matches('-');
    let clean = if clean.is_empty() { "0" } else { clean };
    let words = if let Some((ip, dp)) = clean.split_once('.') {
        let ip = if ip.is_empty() { "0" } else { ip };
        if !ip.chars().all(|c| c.is_ascii_digit()) || !dp.chars().all(|c| c.is_ascii_digit()) || dp.is_empty() {
            return None;
        }
        let iw = if ip == "0" { "zero".to_string() } else { number_to_words(ip.parse().ok()?) };
        let dw: Vec<String> = dp.chars().map(|d| number_to_words(d.to_digit(10).unwrap() as u64)).collect();
        format!("{iw} point {}", dw.join(" "))
    } else {
        if !clean.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        number_to_words(clean.parse().ok()?)
    };
    Some(if neg { format!("minus {words}") } else { words })
}

/// Make signs, ranges and leading-dot decimals explicit before the number rules run.
/// The reference patterns put a word boundary in front of an optional minus, which can only
/// match after a letter or digit, so a real minus was dropped and a range became a subtraction.
fn mark_signs(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(|c| c.is_ascii_digit());
    let mut out = String::with_capacity(text.len() + 16);
    for (i, &c) in chars.iter().enumerate() {
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        if c == '-' || c == '\u{2212}' {
            // A typed hyphen is a minus only when it touches the figure ("- 5" may be a dash).
            // The real minus sign (U+2212) is a minus even with a space after it.
            let mut k = i + 1;
            if c == '\u{2212}' {
                while chars.get(k) == Some(&' ') {
                    k += 1;
                }
            }
            let money = matches!(chars.get(k), Some('$') | Some('\u{a3}'));
            let starts_figure = digit(k) || (money && digit(k + 1)) || (chars.get(k) == Some(&'.') && digit(k + 1));
            if starts_figure {
                match prev {
                    Some(p) if p.is_ascii_digit() => {
                        // 3-5 days is a range; 5−3 with a real minus sign is a subtraction
                        out.push_str(if c == '-' { " to " } else { " minus " });
                        continue;
                    }
                    // gpt-4, pre-2020: the version rule and the hyphen rule read these.
                    // $-5: the currency rule reads the sign.
                    Some(p) if p.is_alphanumeric() || p == '$' || p == '\u{a3}' => {}
                    _ => {
                        out.push_str("minus ");
                        continue;
                    }
                }
            }
        }
        if c == '.' && digit(i + 1) && !prev.is_some_and(|p| p.is_alphanumeric() || p == '.' || p == ',') {
            out.push_str("0."); // .5 -> 0.5
            continue;
        }
        out.push(c);
    }
    out
}

pub fn normalize_numbers(text: &str) -> String {
    let mut t = Regex::new(r"([0-9][0-9,]+[0-9])").unwrap().replace_all(text, |c: &Captures| c[1].replace(',', "")).into_owned();
    t = mark_signs(&t);
    let units = [
        ("ms", "milliseconds"), ("s", "seconds"), ("hz", "hertz"), ("khz", "kilohertz"), ("mhz", "megahertz"),
        ("ghz", "gigahertz"), ("kb", "kilobytes"), ("mb", "megabytes"), ("gb", "gigabytes"), ("tb", "terabytes"),
        ("kbps", "kilobits per second"), ("mbps", "megabits per second"), ("gbps", "gigabits per second"),
        ("bps", "bits per second"), ("cm", "centimeters"), ("km", "kilometers"), ("kg", "kilograms"), ("v", "volts"),
        ("a", "amperes"), ("w", "watts"), ("°c", "degrees celsius"), ("°f", "degrees fahrenheit"),
    ];
    // Multi-letter units in any case; one-letter units (s, V, A, W) only in their real case,
    // so "5 a day" and "3 was" stay words.
    let unit_re = Regex::new(r"\b(-?\d+(?:\.\d+)?)\s*((?i:ms|Hz|kHz|MHz|GHz|kb|mb|gb|tb|bps|kbps|Mbps|Gbps|cm|km|kg|°C|°F)|s|V|A|W)\b").unwrap();
    t = unit_re
        .replace_all(&t, |c: &Captures| {
            let u = c[2].to_lowercase();
            let uw = units.iter().find(|(k, _)| *k == u).map_or(u.clone(), |(_, v)| v.to_string());
            match spell_decimal(&c[1]) {
                Some(w) => format!(" {w} {uw} "),
                None => format!(" {} {} ", &c[1], &c[2]),
            }
        })
        .into_owned();
    for (re, one, many) in [(r"£(-?[0-9,]*[0-9]+(?:\.[0-9]+)?)", "pound", "pounds"), (r"\$(-?[0-9.,]*[0-9]+(?:\.[0-9]+)?)", "dollar", "dollars")] {
        t = Regex::new(re)
            .unwrap()
            .replace_all(&t, |c: &Captures| {
                let clean = c[1].trim_start_matches('-');
                match spell_decimal(&c[1]) {
                    Some(w) => {
                        let v: f64 = clean.parse().unwrap_or(0.0);
                        format!(" {w} {} ", if v.abs() == 1.0 { one } else { many })
                    }
                    None => format!(" {clean} {many} "),
                }
            })
            .into_owned();
    }
    t = Regex::new(r"([0-9]+)/([0-9]+)")
        .unwrap()
        .replace_all(&t, |c: &Captures| {
            let (n, d): (u64, u64) = (c[1].parse().unwrap_or(0), c[2].parse().unwrap_or(0));
            match (n, d) {
                (1, 2) => " one half ".into(),
                (1, 4) => " one quarter ".into(),
                (n, 2) => format!(" {}{} ", number_to_words_and(n), if n == 1 { " half" } else { " halves" }),
                (n, 4) => format!(" {}{} ", number_to_words_and(n), if n == 1 { " quarter" } else { " quarters" }),
                (n, d) => format!(" {} {} ", number_to_words_and(n), ordinal_word(&number_to_words_and(d))),
            }
        })
        .into_owned();
    t = Regex::new(r"(-?[0-9.,]*[0-9]+)%")
        .unwrap()
        .replace_all(&t, |c: &Captures| match spell_decimal(&c[1]) {
            Some(w) => format!(" {w} percent "),
            None => format!(" {} percent ", &c[1]),
        })
        .into_owned();
    t = Regex::new(r"\b[0-9]+(st|nd|rd|th)\b")
        .unwrap()
        .replace_all(&t, |c: &Captures| {
            let digits: String = c[0].chars().filter(|ch| ch.is_ascii_digit()).collect();
            match digits.parse::<u64>() {
                Ok(n) => format!(" {} ", ordinal_word(&number_to_words_and(n))),
                Err(_) => c[0].to_string(),
            }
        })
        .into_owned();
    t = Regex::new(r"\b([a-zA-Z]+)(-?)([0-9]+(?:\.[0-9]+)?)\b")
        .unwrap()
        .replace_all(&t, |c: &Captures| {
            let num = &c[3];
            let w = match num.split_once('.') {
                Some((i, d)) => i.parse().ok().map(|i| {
                    let dw: Vec<String> = d.chars().map(|ch| number_to_words_and(ch.to_digit(10).unwrap() as u64)).collect();
                    format!("{} point {}", number_to_words_and(i), dw.join(" "))
                }),
                None => num.parse().ok().map(number_to_words_and),
            };
            match w {
                Some(w) => format!("{} {w}", &c[1]),
                None => c[0].to_string(),
            }
        })
        .into_owned();
    t = Regex::new(r"\b-?[0-9]+(?:\.[0-9]+)?\b")
        .unwrap()
        .replace_all(&t, |c: &Captures| match spell_decimal(&c[0]) {
            Some(w) => format!(" {w} "),
            None => format!(" {} ", &c[0]),
        })
        .into_owned();
    let rewritten = t != text;
    let mut t = Regex::new(r"\s+").unwrap().replace_all(&t, " ").trim().to_string();
    if rewritten {
        // The rules above pad what they write with spaces. Take back the one they leave in front
        // of the writer's punctuation ("five ." -> "five."); text they did not touch stays as it was.
        t = Regex::new(r" ([,.!?;:])").unwrap().replace_all(&t, "$1").into_owned();
    }
    t
}
