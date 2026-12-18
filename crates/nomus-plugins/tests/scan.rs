//! Scanning, against plugins built into the test binary with `clack-plugin`.

use clack_host::entry::PluginEntry;
use clack_plugin::plugin::features::{AUDIO_EFFECT, INSTRUMENT, STEREO};
use clack_plugin::prelude::*;
use nomus_plugins::{PluginKind, bundle_c_path, describe, find_bundles};

struct TestSynth;

impl Plugin for TestSynth {
    type AudioProcessor<'a> = ();
    type Shared<'a> = ();
    type MainThread<'a> = ();
}

impl DefaultPluginFactory for TestSynth {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.synth", "Test Synth")
            .with_vendor("Nomus tests")
            .with_version("1.2.3")
            .with_features([INSTRUMENT, STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<(), PluginError> {
        Ok(())
    }
}

struct TestDelay;

impl Plugin for TestDelay {
    type AudioProcessor<'a> = ();
    type Shared<'a> = ();
    type MainThread<'a> = ();
}

impl DefaultPluginFactory for TestDelay {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.delay", "Test Delay").with_features([AUDIO_EFFECT])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<(), PluginError> {
        Ok(())
    }
}

#[test]
fn descriptors_become_plugin_infos() {
    let bundle = std::path::Path::new("/plugins/test.clap");
    let c = bundle_c_path(bundle).unwrap();
    let synth = PluginEntry::load_from_clack::<SinglePluginEntry<TestSynth>>(&c).unwrap();
    let infos = describe(&synth, bundle);
    assert_eq!(infos.len(), 1);
    let s = &infos[0];
    assert_eq!(
        (
            s.id.as_str(),
            s.name.as_str(),
            s.vendor.as_str(),
            s.version.as_str()
        ),
        ("org.nomus.test.synth", "Test Synth", "Nomus tests", "1.2.3")
    );
    assert_eq!(s.kind, PluginKind::Instrument);
    assert_eq!(s.features, ["instrument", "stereo"]);
    assert_eq!(s.bundle, bundle);

    let delay = PluginEntry::load_from_clack::<SinglePluginEntry<TestDelay>>(&c).unwrap();
    let d = &describe(&delay, bundle)[0];
    assert_eq!(d.kind, PluginKind::Effect);
    assert_eq!(d.vendor, "");
}

#[test]
fn bundles_are_found_recursively_and_bundle_dirs_are_not_entered() {
    let root = std::env::temp_dir().join(format!("nomus-clap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("a/vendor")).unwrap();
    std::fs::create_dir_all(root.join("b/Mac.clap/Contents")).unwrap();
    std::fs::write(root.join("a/vendor/Synth.clap"), b"").unwrap();
    std::fs::write(root.join("a/readme.txt"), b"").unwrap();
    std::fs::write(root.join("b/Mac.clap/Contents/inner.clap"), b"").unwrap();
    let found = find_bundles(&[
        root.join("a"),
        root.join("b"),
        root.join("missing"),
        root.join("a"),
    ]);
    assert_eq!(
        found,
        [root.join("a/vendor/Synth.clap"), root.join("b/Mac.clap")]
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_file_that_is_not_a_plugin_fails_cleanly() {
    let path = std::env::temp_dir().join(format!("nomus-bogus-{}.clap", std::process::id()));
    std::fs::write(&path, b"not a library").unwrap();
    // SAFETY: the file is not a library, so no foreign code can run.
    assert!(unsafe { nomus_plugins::scan_bundle(&path) }.is_err());
    std::fs::remove_file(&path).ok();
}
