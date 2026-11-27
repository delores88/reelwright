//! The narrator's command line, NVIDIA build (`--features cuda`). Same commands as `rw-voice`.
//! It is a separate program because it cannot start without NVIDIA's runtime DLLs.

fn main() {
    std::process::exit(rw_voice::cli::cuda_main());
}
