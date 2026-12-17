//! Bounded, per-profile disk output shared by participating recorder processes.
//! Only recorder-generated file names are inspected or removed. No network or outside collectors.
use std::{
    cmp::Reverse,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub(super) const MAX_REPORT_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_SETTINGS_REPORT_BYTES: u64 = 512 * 1024;
pub(super) const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
pub(super) const MAX_FILES: usize = 32;
const KEEP: Duration = Duration::from_secs(7 * 86400);
const MAX_TRACKED: usize = 256;
const LOCK_NAME: &str = ".flight-recorder-budget.lock";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owned { Report, Temporary }

fn digits(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|x| x.is_ascii_digit())
}

fn owned(name: &str) -> Option<Owned> {
    let (stem, kind) = if let Some(s) = name.strip_suffix(".json") {
        (s, Owned::Report)
    } else { (name.strip_suffix(".tmp")?, Owned::Temporary) };
    if let Some(id) = stem.strip_prefix("rolling-") {
        let (pid, start) = id.split_once('-')?;
        return (digits(pid, 10) && digits(start, 20)).then_some(kind);
    }
    let id = stem.strip_prefix("incident-")?;
    let id = id.strip_suffix("-before").or_else(|| id.strip_suffix("-after"))?;
    let mut parts = id.rsplitn(3, '-');
    let start = parts.next()?;
    let pid = parts.next()?;
    let request = parts.next()?;
    (digits(pid,10) && digits(start,20) && !request.is_empty() && request.len() <= 64 &&
        request.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(kind)
}

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.is_file() && meta.file_attributes() & 0x400 == 0
    }
    #[cfg(not(windows))]
    { meta.is_file() && !meta.file_type().is_symlink() }
}

struct Limits { total: u64, single: u64, count: usize }
const LIMITS: Limits = Limits{total:MAX_TOTAL_BYTES,single:MAX_REPORT_BYTES,count:MAX_FILES};

struct Entry { path: PathBuf, bytes: u64, age: Duration }

fn lock(dir: &Path) -> io::Result<File> {
    let named = dir.join(LOCK_NAME);
    if let Ok(meta) = fs::symlink_metadata(&named) {
        if !ordinary(&meta) { return Err(io::Error::other("recorder lock is not an ordinary file")); }
    }
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(named)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(fs::TryLockError::WouldBlock) => Err(io::Error::from(io::ErrorKind::WouldBlock)),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

fn reserve(dir: &Path, target: Option<&Path>, lim: &Limits) -> io::Result<()> {
    let now = SystemTime::now();
    let mut records: Vec<Entry> = Vec::new();
    let mut bytes = 0u64;
    let allowed_count = lim.count.saturating_sub(usize::from(target.is_some()));
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(kind) = name.to_str().and_then(owned) else { continue };
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if !ordinary(&meta) { return Err(io::Error::other("recorder output is not an ordinary file")); }
        if kind == Owned::Temporary {
            // The profile lock makes every surviving temporary a stale one.
            fs::remove_file(&path)?;
            continue;
        }
        let age = meta.modified().ok().and_then(|t| now.duration_since(t).ok()).unwrap_or_default();
        if age >= KEEP && Some(path.as_path()) != target {
            fs::remove_file(&path)?;
            continue;
        }
        if records.len() == MAX_TRACKED { return Err(io::Error::other("too many older recorder files; no snapshot written")); }
        bytes = bytes.checked_add(meta.len()).ok_or_else(||io::Error::other("recorder size overflow"))?;
        records.push(Entry{path,bytes:meta.len(),age});
    }
    records.sort_unstable_by_key(|x| Reverse(x.age));
    let mut count = records.len();
    for item in records {
        if bytes <= lim.total.saturating_sub(lim.single) && count <= allowed_count { break; }
        // Preserve the previous checkpoint of this process until a new one is ready.
        if Some(item.path.as_path()) != target {
            fs::remove_file(item.path)?;
            bytes -= item.bytes;
            count -= 1;
        }
    }
    if lim.single > lim.total || bytes > lim.total - lim.single || count > allowed_count {
        return Err(io::Error::other("recorder disk limit; no snapshot written"));
    }
    Ok(())
}

struct Capped<W> { inner: W, left: u64 }
impl<W: Write> Write for Capped<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.left {
            return Err(io::Error::other("recorder snapshot byte limit"));
        }
        let n = self.inner.write(bytes)?;
        self.left -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> { self.inner.flush() }
}

fn write_with(path: &Path, lim: &Limits, produce: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
    if path.file_name().and_then(|s|s.to_str()).and_then(owned) != Some(Owned::Report) {
        return Err(io::Error::other("unexpected recorder snapshot name"));
    }
    let dir = path.parent().ok_or_else(||io::Error::other("missing recorder output parent"))?;
    let _owner = lock(dir)?;
    reserve(dir,Some(path),lim)?;
    let tmp = path.with_extension("tmp");
    let f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = {
        let mut w = Capped { inner: BufWriter::new(f), left: lim.single };
        produce(&mut w).and_then(|()| w.flush())
    }.and_then(|()|fs::rename(&tmp,path));
    if result.is_err() { let _ = fs::remove_file(tmp); }
    result
}

pub(super) fn write_snapshot(path: &Path, settings_only: bool, produce: impl FnOnce(&mut dyn Write)->io::Result<()>) -> io::Result<()> {
    let limits = Limits {
        single: if settings_only { MAX_SETTINGS_REPORT_BYTES } else { LIMITS.single },
        ..LIMITS
    };
    write_with(path,&limits,produce)
}

pub(super) fn maintain(dir: &Path) -> io::Result<()> {
    let _owner = lock(dir)?;
    reserve(dir,None,&Limits{single:0,..LIMITS})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir(tag:&str)->PathBuf {
        let p=std::env::temp_dir().join(format!("rf-diag-budget-{tag}-{}",std::process::id()));
        fs::create_dir(&p).unwrap();
        p
    }
    #[test]
    fn byte_budget_does_not_count_or_delete_unowned_files() {
        let p=dir("limit");
        let other=p.join("observer-local.json");
        let a=p.join("rolling-8-1.json");
        let c=p.join("rolling-8-2.json");
        fs::write(&other,vec![2;200]).unwrap();
        let lim=Limits{single:8,total:14,count:4};
        write_with(&a,&lim,|w|w.write_all(b"12345678")).unwrap();
        write_with(&c,&lim,|w|w.write_all(b"12345678")).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::metadata(&c).unwrap().len(),8);
        assert_eq!(fs::metadata(&other).unwrap().len(),200);
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn exceeding_single_limit_preserves_previous_snapshot_and_leaves_no_temp() {
        let p=dir("single");
        let a=p.join("rolling-8-1.json");
        let lim=Limits{single:8,total:24,count:4};
        write_with(&a,&lim,|w|w.write_all(b"old")).unwrap();
        assert!(write_with(&a,&lim,|w| {w.write_all(b"12345678")?;w.write_all(b"9")}).is_err());
        assert_eq!(fs::read(&a).unwrap(),b"old");
        assert!(!a.with_extension("tmp").exists());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn contending_writers_skip_without_creating_a_snapshot() {
        let p=dir("lock");
        let a=p.join("incident-alpha-beta-8-1-before.json");
        let lim=Limits{single:8,total:24,count:4};
        let owner=lock(&p).unwrap();
        assert_eq!(write_with(&a,&lim,|w|w.write_all(b"report")).unwrap_err().kind(),io::ErrorKind::WouldBlock);
        assert!(!a.exists());
        drop(owner);
        write_with(&a,&lim,|w|w.write_all(b"report")).unwrap();
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn count_temp_retention_and_unowned_names() {
        let p=dir("count");
        let stale=p.join("incident-old-8-1-after.json");
        let keep=p.join("incident-invalid.json");
        let temp=p.join("rolling-8-1.tmp");
        fs::write(&stale,b"old").unwrap();
        File::options().write(true).open(&stale).unwrap()
            .set_times(fs::FileTimes::new().set_modified(SystemTime::now()-KEEP-Duration::from_secs(1))).unwrap();
        fs::write(&keep,b"external").unwrap();
        fs::write(&temp,b"partial").unwrap();
        maintain(&p).unwrap();
        assert!(!stale.exists() && !temp.exists() && keep.exists());
        let lim=Limits{single:8,total:100,count:2};
        for i in 1..=4 { write_with(&p.join(format!("rolling-8-{i}.json")),&lim,|w|w.write_all(b"12")).unwrap(); }
        let own=fs::read_dir(&p).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_str().and_then(owned).is_some()).count();
        assert_eq!(own,2);
        assert!(keep.exists());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn settings_profile_enforces_real_snapshot_byte_limit() {
        let p=dir("settings-real");
        let a=p.join("rolling-21-40.json");
        write_snapshot(&a,true,|w|w.write_all(b"previous")).unwrap();
        let sample=vec![0;MAX_SETTINGS_REPORT_BYTES as usize+1];
        assert!(write_snapshot(&a,true,|w|w.write_all(&sample)).is_err());
        assert_eq!(fs::read(&a).unwrap(),b"previous");
        assert!(!a.with_extension("tmp").exists());
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn writer_subprocess() {
        let Some(p)=std::env::var_os("RF_QA_DISK_FIXTURE_DIR").map(PathBuf::from) else {return;};
        let lim=Limits{single:128,total:500,count:4};
        let mut writes=0;
        for i in 1..=80 {
            let name=p.join(format!("rolling-{}-{i}.json",std::process::id()));
            match write_with(&name,&lim,|w|w.write_all(&[1;128])) {
                Ok(())=>writes+=1,
                Err(e) if e.kind()==io::ErrorKind::WouldBlock=>{},
                Err(e)=>panic!("unexpected quota failure: {e}"),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(writes>0);
    }
    #[test]
    fn three_processes_stay_inside_the_shared_byte_and_file_caps() {
        let p=dir("three");
        let mut writers=Vec::new();
        for _ in 0..3 {
            writers.push(std::process::Command::new(std::env::current_exe().unwrap())
                .env("RF_QA_DISK_FIXTURE_DIR",&p)
                .args(["--exact",&format!("{}::writer_subprocess",module_path!().split_once("::").unwrap().1)])
                .spawn().unwrap());
        }
        for child in &mut writers {assert!(child.wait().unwrap().success());}
        let mut files=0;
        let mut bytes=0;
        for entry in fs::read_dir(&p).unwrap() {
            let entry=entry.unwrap();
            if let Some(k)=entry.file_name().to_str().and_then(owned) {
                assert_eq!(k,Owned::Report);
                files+=1;
                bytes+=entry.metadata().unwrap().len();
            }
        }
        assert!(files>0 && files<=4 && bytes<=500);
        eprintln!("three writers: {files} committed report files, {bytes} total bytes, quota 500");
        fs::remove_dir_all(p).unwrap();
    }
    #[test]
    fn bounded_writer_refuses_a_long_stream_without_publishing_it() {
        let p=dir("burst");
        let a=p.join("rolling-8-1.json");
        let lim=Limits{single:512,total:64*1024,count:2};
        let result=write_with(&a,&lim,|w| {
            for _ in 0..10_000 { w.write_all(b"12345678")?; }
            Ok(())
        });
        assert!(result.is_err());
        assert!(!a.exists() && !a.with_extension("tmp").exists());
        fs::remove_dir_all(p).unwrap();
    }
}
