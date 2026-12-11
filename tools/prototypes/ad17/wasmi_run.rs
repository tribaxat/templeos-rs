//! AD17 T3 (docs/AD17-Runtime.md): run a WASI module under the Wasmi interpreter, the way
//! compile.sh runs it under Wasmtime. Built in templeos-build by `runtime.sh setup`, which
//! makes the Cargo project around this file; the repository's Cargo files are not involved.
//! Usage: wasmi-run ROOT MODULE.wasm [ARGS...]   (ROOT is pre-opened as "/")
//! Unlike `wasmi run`, it maps ROOT to "/" and defines `playground::spawn` (imported by
//! rustc.wasm, never called by a staticlib build) as a function that fails.
use wasmi::{Caller, CompilationMode, Config, Engine, Linker, Module, Store};
use wasmi_wasi::{Dir, WasiCtx, WasiCtxBuilder, ambient_authority};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("usage: wasmi-run ROOT MODULE.wasm [ARGS...]".into());
    }
    let mut config = Config::default();
    config.compilation_mode(match std::env::var("WASMI_MODE").as_deref() {
        Ok("eager") => CompilationMode::Eager,
        Ok("lazy") => CompilationMode::Lazy,
        _ => CompilationMode::LazyTranslation,
    });
    let engine = Engine::new(&config);
    let module = Module::new(&engine, &std::fs::read(&args[1])?[..])?;
    let mut linker = <Linker<WasiCtx>>::new(&engine);
    wasmi_wasi::add_to_linker(&mut linker, |ctx| ctx)?;
    linker.func_wrap("playground", "spawn", |_: Caller<'_, WasiCtx>, _: i32, _: i32| -> i32 {
        panic!("playground::spawn called")
    })?;
    let mut wasi = WasiCtxBuilder::new();
    wasi.inherit_stdio();
    wasi.args(&args[1..])?;
    wasi.preopened_dir(Dir::open_ambient_dir(&args[0], ambient_authority())?, "/")?;
    let mut store = Store::new(&engine, wasi.build());
    let instance = linker.instantiate_and_start(&mut store, &module)?;
    let start = instance.get_typed_func::<(), ()>(&store, "_start")?;
    if let Err(e) = start.call(&mut store, ()) {
        match e.i32_exit_status() {
            Some(code) => std::process::exit(code),
            None => return Err(e.into()),
        }
    }
    Ok(())
}
