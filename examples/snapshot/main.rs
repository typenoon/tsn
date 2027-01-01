// One tsrs program per process. See docs/frontend-snapshot.md.
use std::{env, fs, sync::Arc};
use tsrs_compiler::{ProgramOptions, new_cached_fs_compiler_host, new_program};
use tsrs_core::{CompilerOptions, P, Tristate, tspath};
use tsrs_tsoptions::{ParseConfigHost, get_parsed_command_line_of_config_file};
use tsrs_vfs::{FS, bundled::embed as bundled, osvfs};

#[path = "../../src/snapshot.rs"]
mod bridge;
#[path = "../../src/nodelib.rs"]
pub mod nodelib;
#[path = "../../src/npm.rs"]
pub mod npm;
#[path = "../../src/resolve.rs"]
pub mod resolve;

// This example snapshots the original tsrs program. It never lowers decorators
// to JavaScript, so npm has no generated local imports to remap here.
mod decorators {
    pub fn local_import(_from: &str, _spec: &str) -> Option<&'static str> {
        None
    }
}

// Nor does it plan module evaluation. npm.rs only names this type.
mod module_components {
    #[derive(Clone)]
    pub enum CycleEvent {}
}

struct Host {
    fs: Arc<dyn FS>,
    cwd: String,
}

impl ParseConfigHost for Host {
    fn fs(&self) -> &dyn FS {
        &*self.fs
    }

    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    if args.len() != 3 && !(args.len() == 4 && args[3] == "--dump") {
        return Err("usage: snapshot tsconfig.json output.bin [--dump]".into());
    }
    let host = Host {
        fs: Arc::new(bundled::wrap_fs(osvfs::fs())),
        cwd: tspath::normalize_path(&env::current_dir()?.to_string_lossy()),
    };
    let (config, errors) = get_parsed_command_line_of_config_file(
        &tspath::get_normalized_absolute_path(&args[1], &host.cwd),
        Some(&CompilerOptions::default()),
        None,
        &host,
        None,
    );
    if !errors.is_empty() {
        for d in errors {
            eprintln!("TS{}: {}", d.code(), d.localize());
        }
        return Err("invalid tsconfig".into());
    }
    let compiler_host =
        new_cached_fs_compiler_host(&host.cwd, host.fs, &bundled::lib_path(), None, None, None);
    let mut options = ProgramOptions::new(P::new(config.ok_or("missing config")?), compiler_host);
    options.single_threaded = Tristate::True;
    let ctx = tsrs_compiler::Context::default();
    let program = new_program(&ctx, options).map_err(|e| e.to_string())?;
    let mut checker = program.get_type_checker(&ctx);
    let snapshot = bridge::collect(program, &mut checker)?;
    fs::write(&args[2], snapshot.encode()?)?;
    if args.len() == 4 {
        snapshot.dump();
    }
    Ok(())
}

fn main() {
    // Match the compiler's stack allowance for recursive checker calls.
    let result = std::thread::Builder::new()
        .stack_size(4 << 30)
        .spawn(|| run().map_err(|e| e.to_string()))
        .expect("start snapshot thread")
        .join()
        .expect("snapshot thread panicked");
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
