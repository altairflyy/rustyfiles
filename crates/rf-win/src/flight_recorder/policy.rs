//! Recorder policy is explicit per application build; a non-QA build keeps the old opt-in.
pub const ENABLE_FLAG: &str = "flight-recorder.enabled";
pub const DISABLE_FLAG: &str = "flight-recorder.disabled";
pub const ENV: &str = "RUSTYFILES_FLIGHT_RECORDER";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Disabled,
    Settings,
    Full,
}

pub fn decision(qa_default: bool, enabled_file: bool, disabled_file: bool, env: Option<&std::ffi::OsStr>) -> Decision {
    use std::ffi::OsStr;
    let requested = env == Some(OsStr::new("1")) || enabled_file;
    let qa_opt_out = qa_default && (disabled_file || env == Some(OsStr::new("0")));
    if qa_opt_out { Decision::Disabled }
    else if requested { Decision::Full }
    else if qa_default { Decision::Settings }
    else { Decision::Disabled }
}

pub fn from_config(config: &std::path::Path, qa_default: bool) -> Decision {
    decision(qa_default, config.join(ENABLE_FLAG).is_file(), config.join(DISABLE_FLAG).is_file(),
        std::env::var_os(ENV).as_deref())
}

pub fn set_qa_disabled(config: &std::path::Path, disabled: bool) -> std::io::Result<()> {
    let marker = config.join(DISABLE_FLAG);
    if disabled {
        std::fs::create_dir_all(config)?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && marker.is_file() => Ok(()),
            Err(e) => Err(e),
        }
    } else {
        match std::fs::remove_file(marker) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    #[test]
    fn qa_defaults_on_and_explicit_opt_out_wins_legacy_requests() {
        assert_eq!(decision(true,false,false,None),Decision::Settings);
        assert_eq!(decision(true,true,false,None),Decision::Full);
        assert_eq!(decision(true,false,false,Some(OsStr::new("1"))),Decision::Full);
        assert_eq!(decision(true,true,true,Some(OsStr::new("1"))),Decision::Disabled);
        assert_eq!(decision(true,true,false,Some(OsStr::new("0"))),Decision::Disabled);
        assert_eq!(decision(true,false,false,Some(OsStr::new("invalid"))),Decision::Settings);
    }
    #[test]
    fn ui_marker_is_idempotent_and_does_not_remove_legacy_opt_in() {
        let path=std::env::temp_dir().join(format!("rf-recorder-policy-{}",std::process::id()));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join(ENABLE_FLAG),b"legacy").unwrap();
        set_qa_disabled(&path,true).unwrap();
        set_qa_disabled(&path,true).unwrap();
        assert!(path.join(DISABLE_FLAG).is_file());
        assert_eq!(std::fs::read(path.join(ENABLE_FLAG)).unwrap(),b"legacy");
        set_qa_disabled(&path,false).unwrap();
        set_qa_disabled(&path,false).unwrap();
        assert!(!path.join(DISABLE_FLAG).exists());
        std::fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn non_qa_keeps_existing_env_and_enable_marker_semantics() {
        assert_eq!(decision(false,false,false,None),Decision::Disabled);
        assert_eq!(decision(false,false,false,Some(OsStr::new("0"))),Decision::Disabled);
        assert_eq!(decision(false,true,true,Some(OsStr::new("0"))),Decision::Full);
        assert_eq!(decision(false,false,true,Some(OsStr::new("1"))),Decision::Full);
    }
}
