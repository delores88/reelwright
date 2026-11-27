//! The narrator's command line, CPU build. See `rw_voice::cli` for the commands.

fn main() {
    std::process::exit(rw_voice::cli::main(rw_voice::Backend::CpuMapped));
}
