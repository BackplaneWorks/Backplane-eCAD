//! Generated dynamic bindings. Keep the loaded library alive as long as any
//! document handle exists. No search relative to a design's working directory.
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

impl Blood {
    /// Optional FFI entrypoint (`kb_ipc_discard_lazy`).
    /// Returns `None` when running against an older `libkicad_blood` binary.
    pub unsafe fn ipc_discard_lazy(&self, server: u64, path: *const u8, len: usize) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, *const u8, usize) -> i32> =
            unsafe { self.__library.get(b"kb_ipc_discard_lazy\0").ok()? };
        Some(unsafe { f(server, path, len) })
    }
    /// Optional FFI entrypoint (`kb_ipc_discard_sheet`).
    /// Drops one exact server-owned lazy sheet on behalf of `root` if no other attached owner remains.
    pub unsafe fn ipc_discard_sheet(
        &self,
        server: u64,
        root: *const u8,
        root_len: usize,
        sheet: *const u8,
        sheet_len: usize,
    ) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, *const u8, usize, *const u8, usize) -> i32> =
            unsafe { self.__library.get(b"kb_ipc_discard_sheet\0").ok()? };
        Some(unsafe { f(server, root, root_len, sheet, sheet_len) })
    }
    /// Optional FFI entrypoint (`kb_ipc_package`): tells the server which package's libraries agents get.
    pub unsafe fn ipc_package(&self, server: u64, file: *const u8, len: usize) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, *const u8, usize) -> i32> =
            unsafe { self.__library.get(b"kb_ipc_package\0").ok()? };
        Some(unsafe { f(server, file, len) })
    }
    /// Optional FFI entrypoint (`kb_ipc_sim`): lets agents run simulations. An engine that has it has the three below too.
    pub unsafe fn ipc_sim(&self, server: u64, ngspice: *const u8, len: usize) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, *const u8, usize) -> i32> =
            unsafe { self.__library.get(b"kb_ipc_sim\0").ok()? };
        Some(unsafe { f(server, ngspice, len) })
    }
    /// Optional FFI entrypoint (`kb_ipc_work`).
    pub unsafe fn ipc_work(&self, server: u64, ticket: u64, len: *mut u64) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, u64, *mut u64) -> i32> =
            unsafe { self.__library.get(b"kb_ipc_work\0").ok()? };
        Some(unsafe { f(server, ticket, len) })
    }
    /// Optional FFI entrypoint (`kb_ipc_sim_tick`).
    pub unsafe fn ipc_sim_tick(&self, server: u64, running: *mut u64) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, *mut u64) -> i32> =
            unsafe { self.__library.get(b"kb_ipc_sim_tick\0").ok()? };
        Some(unsafe { f(server, running) })
    }
    /// Optional FFI entrypoint (`kb_ipc_sim_end`).
    pub unsafe fn ipc_sim_end(&self, server: u64) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64) -> i32> = unsafe { self.__library.get(b"kb_ipc_sim_end\0").ok()? };
        Some(unsafe { f(server) })
    }
    /// Optional FFI entrypoint (`kb_doc_mark_saved_at`) introduced after `06e069ab`.
    /// Returns `None` when running against an older `libkicad_blood` binary.
    pub unsafe fn doc_mark_saved_at(&self, doc: u64, revision: u64) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, u64) -> i32> =
            unsafe { self.__library.get(b"kb_doc_mark_saved_at\0").ok()? };
        Some(unsafe { f(doc, revision) })
    }
    /// Optional FFI entrypoint (`kb_doc_saved_revision`), as new as `kb_doc_mark_saved_at`.
    pub unsafe fn doc_saved_revision(&self, doc: u64, out: *mut u64) -> Option<i32> {
        let f: libloading::Symbol<unsafe extern "C" fn(u64, *mut u64) -> i32> =
            unsafe { self.__library.get(b"kb_doc_saved_revision\0").ok()? };
        Some(unsafe { f(doc, out) })
    }
    pub fn can_mark_saved_at(&self) -> bool {
        unsafe { self.__library.get::<unsafe extern "C" fn(u64, u64) -> i32>(b"kb_doc_mark_saved_at\0").is_ok() }
    }
}

use std::{
    path::{Path, PathBuf},
    sync::RwLock,
};

static INSTALLED: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Name the folder that holds the installed library, for a program whose Blood
/// runtime is neither beside it nor in the environment. It may be called again,
/// for a runtime installed while the program runs; a library already loaded
/// stays. The caller answers for the folder: its library must match this crate.
pub fn use_installed(dir: PathBuf) -> Result<(), String> {
    if !dir.is_absolute() || !dir.join(libloading::library_filename("kicad_blood")).is_file() {
        return Err(format!("No Blood library in {}", dir.display()));
    }
    *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(dir);
    Ok(())
}

/// Where the runtime's library, programs and share/kicad may be, best first:
/// the environment's, beside this program, then the installed one. Never the
/// user's PATH or a design's folder.
pub fn runtime_dirs() -> Vec<PathBuf> {
    let env_path = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let absolute = |name| env_path(name).filter(|path| path.is_absolute());
    let resolved_lib = |name| {
        env_path(name).and_then(|path| {
            std::fs::canonicalize(&path)
                .ok()
                .or_else(|| std::path::absolute(&path).ok())
        })
    };
    dirs(
        absolute("BACKPLANE_ECAD")
            .or_else(|| absolute("BACKPLANE_KICAD_BLOOD"))
            .as_deref(),
        resolved_lib("BACKPLANE_ECAD_LIB")
            .or_else(|| resolved_lib("KICAD_BLOOD_LIB"))
            .as_deref(),
        std::env::current_exe().ok().as_deref(),
        INSTALLED.read().unwrap_or_else(|e| e.into_inner()).as_deref(),
    )
}

fn dirs(
    root: Option<&Path>,
    lib: Option<&Path>,
    exe: Option<&Path>,
    installed: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    dirs.extend(lib.and_then(Path::parent).map(Path::to_owned));
    if let Some(root) = root {
        dirs.extend(["build", "bin", "lib", ""].map(|dir| root.join(dir)));
    }
    if let Some(dir) = exe.and_then(Path::parent) {
        dirs.extend([dir.join("kicad-blood"), dir.to_owned()]);
    }
    dirs.extend(installed.map(Path::to_owned));
    dirs
}

/// One of the runtime's programs, such as `blood-kicad-cli`.
pub fn program(name: &str) -> Option<PathBuf> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    runtime_dirs()
        .into_iter()
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}

/// BACKPLANE_ECAD_LIB (or legacy KICAD_BLOOD_LIB) overrides both packaged and development locations.
pub fn library_path() -> Result<PathBuf, String> {
    if let Some((var, path)) = std::env::var_os("BACKPLANE_ECAD_LIB")
        .filter(|v| !v.is_empty())
        .map(|p| ("BACKPLANE_ECAD_LIB", p))
        .or_else(|| {
            std::env::var_os("KICAD_BLOOD_LIB")
                .filter(|v| !v.is_empty())
                .map(|p| ("KICAD_BLOOD_LIB", p))
        })
    {
        return std::fs::canonicalize(&path).map_err(|e| format!("{var} {path:?}: {e}"));
    }
    let name = libloading::library_filename("kicad_blood");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let adjacent = exe.with_file_name(&name);
    if let Some(path) = runtime_dirs()
        .into_iter()
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
    {
        return Ok(path);
    }
    // A release run from this checkout also uses scripts/build-ffi.sh.
    // Installed binaries use the adjacent library or an explicit override.
    if exe.starts_with(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap(),
    ) || cfg!(debug_assertions)
    {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for dir in ["build", "ffi", "."] {
            let candidate = root.join(dir).join(&name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(format!(
        "Missing {}. Set BACKPLANE_ECAD_LIB to the Backplane-eCAD shared library.",
        adjacent.display()
    ))
}

/// # Safety
/// The installed library (including any environment override) must be trusted
/// and implement the C ABI from the header used to build this crate.
pub unsafe fn load() -> Result<Blood, String> {
    let path = library_path()?;
    unsafe { open(&path).and_then(|lib| Blood::from_library(lib)) }
        .map_err(|e| format!("Loading {}: {e}", path.display()))
}

#[cfg(not(windows))]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    unsafe { libloading::Library::new(path) }
}

/// The package keeps the C runtime beside the library, where Windows looks only
/// when asked to: by default it searches the program's folder.
#[cfg(windows)]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    use libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, Library,
    };
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
    // These flags need a full path with backslashes.
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    unsafe { Library::load_with_flags(path, flags) }.map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One that the bindings had too would be required of every engine, and an older one would not load.
    #[test]
    fn optional_functions_are_not_in_the_bindings() {
        let bindings = include_str!(concat!(env!("OUT_DIR"), "/bindings.rs"));
        for name in ["kb_doc_mark_saved_at", "kb_doc_saved_revision", "kb_ipc_discard_lazy", "kb_ipc_discard_sheet", "kb_ipc_package", "kb_ipc_sim", "kb_ipc_work", "kb_ipc_sim_tick", "kb_ipc_sim_end"] {
            assert!(include_str!("../../../ffi/kicad_blood.h").contains(name), "{name}");
            assert!(!bindings.contains(name), "{name}");
        }
    }

    #[test]
    fn environment_then_beside_then_installed() {
        let got = dirs(
            Some(Path::new("/dev/blood")),
            Some(Path::new("/lib/libkicad_blood.so")),
            Some(Path::new("/app/editor")),
            Some(Path::new("/kicad/1/bin")),
        );
        let want = [
            "/lib", "/dev/blood/build", "/dev/blood/bin", "/dev/blood/lib", "/dev/blood/",
            "/app/kicad-blood", "/app", "/kicad/1/bin",
        ];
        assert_eq!(got, want.map(PathBuf::from));
        assert!(dirs(None, None, None, None).is_empty());
    }

    #[test]
    fn an_installed_folder_needs_its_library() {
        let dir = std::env::temp_dir().join(format!("blood-installed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(use_installed(dir.clone()).is_err());
        assert!(use_installed("relative".into()).is_err());
        let file = dir.join(libloading::library_filename("kicad_blood"));
        std::fs::write(&file, []).unwrap();
        use_installed(dir.clone()).unwrap();
        assert_eq!(runtime_dirs().last(), Some(&dir));
        // named, but no library: an error with its path, never a crash
        if std::env::var_os("BACKPLANE_ECAD_LIB").is_none()
            && std::env::var_os("KICAD_BLOOD_LIB").is_none()
            && std::env::var_os("BACKPLANE_ECAD").is_none()
            && std::env::var_os("BACKPLANE_KICAD_BLOOD").is_none()
        {
            assert!(unsafe { load() }.err().unwrap().contains(file.to_str().unwrap()));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
