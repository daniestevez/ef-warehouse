use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    match ef_warehouse_world_build::build_script_main(&out.join("world.rs")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: could not generate the EVE Frontier world bindings: {e:#}");
            ExitCode::FAILURE
        }
    }
}
