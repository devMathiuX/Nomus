//! VST3 plugin hosting.
//!
//! It finds `.vst3` bundles in the standard locations, loads their modules, lists the
//! audio classes they contain, and runs plugin instances ([`Vst3Plugin`],
//! [`Vst3Processor`]) much like the CLAP side of this crate. Plugin ids are
//! `vst3:` followed by the class id in hex, so they never collide with CLAP ids.
//!
//! As with CLAP, loading a module runs its code in-process.

// VST3 is a C++ ABI full of signed counts and enums whose integer type differs between
// Windows and other systems, so these casts are expected here.
#![allow(clippy::cast_possible_wrap, clippy::unnecessary_cast)]

use std::ffi::c_char;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ::vst3::ComPtr;
use ::vst3::Steinberg::{
    IPluginFactory, IPluginFactory2, IPluginFactory2Trait, IPluginFactoryTrait, PClassInfo,
    PClassInfo2, PFactoryInfo, TUID, kResultOk,
};

use crate::{PluginInfo, PluginKind, ScanError};

mod com;
mod editor;
mod plugin;
mod processor;
mod window;

pub use plugin::Vst3Plugin;
pub use processor::Vst3Processor;

/// The raw VST3 bindings, for code that implements test plugins.
pub use ::vst3 as sys;

/// Prefix of every VST3 plugin id.
pub const ID_PREFIX: &str = "vst3:";

/// Category of the classes that are audio plugins (`kVstAudioEffectClass`).
const AUDIO_CLASS: &str = "Audio Module Class";

/// Directories searched for `.vst3` bundles, in order: entries of the `VST3_PATH`
/// environment variable, then the per-user and system locations of the VST3 standard
/// for this OS. Directories that do not exist are included; [`find_bundles`] skips them.
pub fn search_paths() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("VST3_PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(h) = &home {
            dirs.push(h.join("Library/Audio/Plug-Ins/VST3"));
        }
        dirs.push(PathBuf::from("/Library/Audio/Plug-Ins/VST3"));
    } else if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("Common")
                    .join("VST3"),
            );
        }
        if let Some(common) = std::env::var_os("COMMONPROGRAMFILES") {
            dirs.push(PathBuf::from(common).join("VST3"));
        }
    } else {
        if let Some(h) = &home {
            dirs.push(h.join(".vst3"));
        }
        dirs.push(PathBuf::from("/usr/lib/vst3"));
        dirs.push(PathBuf::from("/usr/local/lib/vst3"));
    }
    dirs
}

/// Most directory levels [`find_bundles`] descends below each search path.
const MAX_DEPTH: usize = 8;

/// Finds `.vst3` bundles under `dirs`, recursively, sorted and without duplicates. A
/// directory named `*.vst3` is a bundle and is not searched further.
pub fn find_bundles(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_bundle(&path) {
                out.push(path);
            } else if depth < MAX_DEPTH && path.is_dir() {
                walk(&path, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        walk(dir, 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// Whether `path` looks like a VST3 bundle by name.
pub fn is_bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("vst3"))
}

/// Whether `id` names a VST3 plugin (see [`ID_PREFIX`]).
pub fn is_vst3_id(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

/// The Nomus plugin id of the class `cid`: [`ID_PREFIX`] and the class id in the
/// SDK's canonical hex form (the same on every OS).
pub fn plugin_id(cid: &TUID) -> String {
    let b: [u8; 16] = cid.map(|c| c as u8);
    let word = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (l1, l2) = if cfg!(windows) {
        // COM-compatible byte order on Windows.
        let l1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let hi = u16::from_le_bytes([b[4], b[5]]);
        let lo = u16::from_le_bytes([b[6], b[7]]);
        (l1, (u32::from(hi) << 16) | u32::from(lo))
    } else {
        (word(0), word(4))
    };
    format!("{ID_PREFIX}{l1:08X}{l2:08X}{:08X}{:08X}", word(8), word(12))
}

/// A loaded VST3 module: its library and plugin factory. Cheap to clone; the library
/// stays loaded until the last clone (and every plugin made from it) is gone.
#[derive(Clone)]
pub struct Module(Arc<ModuleInner>);

impl std::fmt::Debug for Module {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Module").finish_non_exhaustive()
    }
}

struct ModuleInner {
    factory: Option<ComPtr<IPluginFactory>>,
    library: Option<library::Library>,
}

// SAFETY: the factory pointer is a COM object usable from any thread, library handles
// are process-wide, and CoreFoundation reference counting is thread-safe.
unsafe impl Send for ModuleInner {}
// SAFETY: as above; the inner state is never mutated outside `drop`.
unsafe impl Sync for ModuleInner {}

impl Drop for ModuleInner {
    fn drop(&mut self) {
        // Release the factory before the module exits and its code is unloaded.
        self.factory = None;
        if let Some(lib) = self.library.take() {
            lib.exit();
        }
    }
}

impl Module {
    /// Loads the bundle at `path` (a `.vst3` directory, or a single `.vst3` file on
    /// Windows).
    ///
    /// # Safety
    ///
    /// This runs the module's initialization code in this process. The caller must trust
    /// the file to be a well-behaved VST3 plugin.
    pub unsafe fn load(path: &Path) -> Result<Self, ScanError> {
        let err = |message: String| ScanError::Load {
            path: path.to_path_buf(),
            message,
        };
        // SAFETY: forwarded to the caller.
        let (library, factory) = unsafe { library::Library::open(path) }.map_err(err)?;
        Ok(Self(Arc::new(ModuleInner {
            factory: Some(factory),
            library: Some(library),
        })))
    }

    /// Wraps a factory that lives in this process (for tests and built-in plugins).
    pub fn from_factory(factory: ComPtr<IPluginFactory>) -> Self {
        Self(Arc::new(ModuleInner {
            factory: Some(factory),
            library: None,
        }))
    }

    pub(crate) fn factory(&self) -> &ComPtr<IPluginFactory> {
        self.0.factory.as_ref().expect("factory lives until drop")
    }

    /// Lists the audio plugins the module exposes; `bundle` is recorded in each entry.
    pub fn describe(&self, bundle: &Path) -> Vec<PluginInfo> {
        let factory = self.factory();
        let factory2 = factory.cast::<IPluginFactory2>();
        let mut factory_vendor = String::new();
        // SAFETY: plain struct out-parameters of the factory's documented methods.
        unsafe {
            let mut info: PFactoryInfo = std::mem::zeroed();
            if factory.getFactoryInfo(&raw mut info) == kResultOk {
                factory_vendor = text(&info.vendor);
            }
        }
        // SAFETY: as above.
        let count = unsafe { factory.countClasses() }.max(0);
        let mut out = Vec::new();
        for i in 0..count {
            // SAFETY: as above; `i` is in range.
            let info2 = factory2.as_ref().and_then(|f| unsafe {
                let mut info: PClassInfo2 = std::mem::zeroed();
                (f.getClassInfo2(i, &raw mut info) == kResultOk).then_some(info)
            });
            let (cid, category, name, subcategories, vendor, version) = if let Some(i2) = info2 {
                (
                    i2.cid,
                    text(&i2.category),
                    text(&i2.name),
                    text(&i2.subCategories),
                    text(&i2.vendor),
                    text(&i2.version),
                )
            } else {
                // SAFETY: as above.
                let Some(i1) = (unsafe {
                    let mut info: PClassInfo = std::mem::zeroed();
                    (factory.getClassInfo(i, &raw mut info) == kResultOk).then_some(info)
                }) else {
                    continue;
                };
                (
                    i1.cid,
                    text(&i1.category),
                    text(&i1.name),
                    String::new(),
                    String::new(),
                    String::new(),
                )
            };
            if category != AUDIO_CLASS {
                continue;
            }
            let features: Vec<String> = subcategories
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let kind = if features
                .iter()
                .any(|f| f.eq_ignore_ascii_case("Instrument"))
            {
                PluginKind::Instrument
            } else {
                // Every other audio class processes audio. Not all say "Fx": key and
                // pitch analyzers or mastering tools often only name their speciality.
                PluginKind::Effect
            };
            let id = plugin_id(&cid);
            out.push(PluginInfo {
                name: if name.is_empty() { id.clone() } else { name },
                id,
                vendor: if vendor.is_empty() {
                    factory_vendor.clone()
                } else {
                    vendor
                },
                version,
                features,
                kind,
                bundle: bundle.to_path_buf(),
            });
        }
        out
    }

    /// The class id behind the Nomus plugin `id`, if the module has it.
    pub(crate) fn find_class(&self, id: &str) -> Option<TUID> {
        let factory = self.factory();
        // SAFETY: as in `describe`.
        let count = unsafe { factory.countClasses() }.max(0);
        (0..count).find_map(|i| {
            // SAFETY: as in `describe`.
            let info = unsafe {
                let mut info: PClassInfo = std::mem::zeroed();
                (factory.getClassInfo(i, &raw mut info) == kResultOk).then_some(info)
            }?;
            (text(&info.category) == AUDIO_CLASS && plugin_id(&info.cid) == id).then_some(info.cid)
        })
    }
}

/// A NUL-terminated (or full) C char array as a trimmed string.
pub(crate) fn text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

/// A NUL-terminated (or full) UTF-16 array as a trimmed string.
pub(crate) fn wide_text(chars: &[u16]) -> String {
    let end = chars.iter().position(|c| *c == 0).unwrap_or(chars.len());
    String::from_utf16_lossy(&chars[..end]).trim().to_owned()
}

/// `GetPluginFactory`, the entry point of every VST3 module.
type GetFactory = unsafe extern "system" fn() -> *mut IPluginFactory;

mod library {
    use super::{ComPtr, GetFactory, IPluginFactory, Path, PathBuf};
    #[cfg(not(windows))]
    use std::ffi::c_void;

    /// The loaded module library plus whatever its exit function needs.
    pub(super) struct Library {
        lib: libloading::Library,
        #[cfg(target_os = "macos")]
        _bundle: core_foundation::bundle::CFBundle,
    }

    /// The architecture folder inside `Contents` for this build.
    fn arch_dir() -> &'static str {
        if cfg!(target_os = "macos") {
            "MacOS"
        } else if cfg!(all(windows, target_arch = "x86_64")) {
            "x86_64-win"
        } else if cfg!(all(windows, target_arch = "aarch64")) {
            "arm64-win"
        } else if cfg!(windows) {
            "x86-win"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64-linux"
        } else if cfg!(target_arch = "x86") {
            "i386-linux"
        } else {
            "x86_64-linux"
        }
    }

    /// The binary inside the bundle at `path`.
    fn binary(path: &Path) -> Result<PathBuf, String> {
        if path.is_file() {
            // Old single-file layout (Windows).
            return Ok(path.to_path_buf());
        }
        let stem = path
            .file_stem()
            .ok_or_else(|| "bundle has no name".to_string())?;
        let dir = path.join("Contents").join(arch_dir());
        let mut candidates = Vec::new();
        if cfg!(target_os = "macos") {
            candidates.push(dir.join(stem));
        } else if cfg!(windows) {
            candidates.push(dir.join(path.file_name().unwrap_or(stem)));
            if cfg!(target_arch = "aarch64") {
                let x = path.join("Contents").join("arm64x-win");
                candidates.push(x.join(path.file_name().unwrap_or(stem)));
            }
        } else {
            let mut so = stem.to_os_string();
            so.push(".so");
            candidates.push(dir.join(so));
        }
        if let Some(found) = candidates.iter().find(|c| c.is_file()) {
            return Ok(found.clone());
        }
        // Fall back to the only file in the architecture folder, if there is one.
        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        match files.as_slice() {
            [one] => Ok(one.clone()),
            _ => Err(format!("no binary for this platform in {}", dir.display())),
        }
    }

    impl Library {
        /// Loads the module, runs its entry function and gets its factory.
        ///
        /// # Safety
        ///
        /// Runs the module's code; see [`super::Module::load`].
        pub(super) unsafe fn open(path: &Path) -> Result<(Self, ComPtr<IPluginFactory>), String> {
            let bin = binary(path)?;
            // SAFETY: forwarded to the caller.
            let lib = unsafe { libloading::Library::new(&bin) }.map_err(|e| e.to_string())?;
            #[cfg(target_os = "macos")]
            let bundle = {
                use core_foundation::base::TCFType;
                let url = core_foundation::url::CFURL::from_path(path, true)
                    .ok_or_else(|| "bad bundle path".to_string())?;
                let bundle = core_foundation::bundle::CFBundle::new(url)
                    .ok_or_else(|| "not a bundle".to_string())?;
                // SAFETY: documented entry point of macOS VST3 modules (older ones
                // spell it with a capital B).
                unsafe {
                    type Entry = unsafe extern "C" fn(*mut c_void) -> bool;
                    let entry = lib
                        .get::<Entry>(b"bundleEntry\0")
                        .or_else(|_| lib.get::<Entry>(b"BundleEntry\0"));
                    if let Ok(entry) = entry
                        && !entry(bundle.as_concrete_TypeRef().cast())
                    {
                        return Err("bundleEntry failed".into());
                    }
                }
                bundle
            };
            #[cfg(windows)]
            // SAFETY: documented optional entry point of Windows VST3 modules.
            unsafe {
                if let Ok(entry) = lib.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0")
                    && !entry()
                {
                    return Err("InitDll failed".into());
                }
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            // SAFETY: documented entry point of Linux VST3 modules; it receives the
            // library handle, which stays valid while `lib` is loaded.
            let lib = unsafe {
                let handle = libloading::os::unix::Library::from(lib).into_raw();
                let unix = libloading::os::unix::Library::from_raw(handle);
                if let Ok(entry) =
                    unix.get::<unsafe extern "C" fn(*mut c_void) -> bool>(b"ModuleEntry\0")
                    && !entry(handle)
                {
                    return Err("ModuleEntry failed".into());
                }
                libloading::Library::from(unix)
            };
            Self::factory(Self {
                lib,
                #[cfg(target_os = "macos")]
                _bundle: bundle,
            })
        }

        fn factory(self) -> Result<(Self, ComPtr<IPluginFactory>), String> {
            // SAFETY: `GetPluginFactory` is the VST3 entry point; it returns a factory
            // whose reference the caller owns.
            let factory = unsafe {
                let get = self
                    .lib
                    .get::<GetFactory>(b"GetPluginFactory\0")
                    .map_err(|e| e.to_string())?;
                ComPtr::from_raw(get())
            };
            if let Some(f) = factory {
                Ok((self, f))
            } else {
                self.exit();
                Err("GetPluginFactory returned nothing".into())
            }
        }

        /// Runs the module's exit function and unloads it.
        pub(super) fn exit(self) {
            let names: &[&[u8]] = if cfg!(target_os = "macos") {
                &[b"bundleExit\0", b"BundleExit\0"]
            } else if cfg!(windows) {
                &[b"ExitDll\0"]
            } else {
                &[b"ModuleExit\0"]
            };
            // SAFETY: documented exit point, called once after every object is gone.
            unsafe {
                if let Some(exit) = names
                    .iter()
                    .find_map(|n| self.lib.get::<unsafe extern "C" fn() -> bool>(n).ok())
                {
                    exit();
                }
            }
        }
    }
}
