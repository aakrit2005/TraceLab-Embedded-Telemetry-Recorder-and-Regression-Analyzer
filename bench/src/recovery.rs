use crate::linux;
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, Error},
    path::Path,
    process::Command,
};
use tracelab_core::{
    record::{scan_prefix, Session},
    samples::{scan_samples, Digest, SampleWriter},
};

pub fn recover(src: &Path, dst: &Path) -> io::Result<Value> {
    // Find the stop point first so the session can precede all recovered batches.
    let mut expected = Digest::new();
    let prefix = scan_prefix(src, |b| expected.update(b).expect("validated batch"))?;
    let source = prefix
        .source
        .as_ref()
        .ok_or_else(|| Error::other("no verified session"))?;
    let session = Session {
        source: format!(
            "recovered: {source}; stop={}; last_seq={}",
            prefix.stop_reason,
            prefix.last_sequence.unwrap()
        ),
    };
    let mut writer = SampleWriter::create(dst, &session, 1024 * 1024)?;
    let mut writes = Ok(());
    let second = scan_prefix(src, |b| {
        if writes.is_ok() {
            writes = writer.write(b);
        }
    })?;
    writes?;
    if second != prefix {
        return Err(Error::other("source changed during recovery"));
    }
    writer.finish()?;
    let mut actual = Digest::new();
    let scan = scan_samples(dst, |b| actual.update(b))?;
    if (scan.batches, scan.samples, actual.finish())
        != (prefix.batches, prefix.samples, expected.finish())
    {
        return Err(Error::other("rewrite failed verification"));
    }
    Ok(json!({"prefix":prefix,"session":session,"verified":true}))
}

// Each invocation gets a private work directory and a new, immutable run record.
pub fn experiment(
    step: &str,
    name: &str,
    settings: Value,
    run: impl FnOnce(&Path, &mut Value) -> io::Result<bool>,
) -> io::Result<bool> {
    let dir = Path::new("target/bench").join(format!("{name}-{}", std::process::id()));
    fs::create_dir_all("target/bench")?;
    fs::create_dir(&dir)?;
    let rev = linux::command("git", &["rev-parse", "HEAD"]);
    fs::create_dir_all("evidence/0b")?;
    let base = format!("evidence/0b/{name}-{:.12}", rev);
    let mut path = format!("{base}.json");
    for i in 1.. {
        if !Path::new(&path).exists()
            && !Path::new("target/bench")
                .join(Path::new(&path).file_name().unwrap())
                .with_extension("mcap")
                .exists()
        {
            break;
        }
        path = format!("{base}-{i}.json");
    }
    let file = File::create_new(&path)?;
    let mut report = json!({"step":step,"evidence":path,"experiment":name,"git_revision":rev,
        "release":!cfg!(debug_assertions),"machine":linux::machine(&dir),
        "started_utc":linux::command("date",&["-u","+%FT%TZ"]),"settings":settings,"runs":[]});
    let result = run(&dir, &mut report);
    if let Err(e) = &result {
        report["error"] = json!(e.to_string());
    }
    report["integrity"] = json!(matches!(result, Ok(true)));
    serde_json::to_writer_pretty(file, &report)?;
    println!("{path} integrity={}", report["integrity"]);
    fs::remove_dir_all(dir)?;
    result
}

pub fn matrix() -> io::Result<bool> {
    let mut ok = true;
    for codec in [
        "none",
        #[cfg(feature = "lz4")]
        "lz4",
        #[cfg(feature = "zstd")]
        "zstd",
    ] {
        ok &= experiment(
            "0b.2",
            &format!("recover-matrix-{codec}"),
            json!({"chunk_size":16384,"compression":codec,
            "flush_ms":null,"sync_ms":null,"streams":4,"batches":200,"batch_samples":125}),
            |dir, report| {
                let original = dir.join("original.mcap");
                let mut w = SampleWriter::create(
                    &original,
                    &Session {
                        source: "recovery matrix".into(),
                    },
                    16384,
                )?;
                let mut batches = Vec::new();
                for i in 0..200 {
                    let mut b = crate::batch((i % 4) as u16, i / 4 * 125);
                    b.values.truncate(125);
                    w.write(&b)?;
                    batches.push(b);
                }
                w.finish()?;
                let out = Command::new("python3")
                    .args(["-c", include_str!("../matrix.py")])
                    .arg(&original)
                    .arg(codec)
                    .output()?;
                if !out.status.success() {
                    return Err(Error::other(
                        String::from_utf8_lossy(&out.stderr).to_string(),
                    ));
                }
                let plan: Value = serde_json::from_slice(&out.stdout)?;
                report["independent_reader"] = plan["reader"].clone();
                report["chunks"] = plan["chunks"].clone();
                let bytes = fs::read(original)?;
                report["file_bytes"] = json!(bytes.len());
                let part = dir.join("cut.mcap");
                let mut passed = true;
                for mut row in plan["cuts"].as_array().unwrap().iter().cloned() {
                    let cut = row["offset"].as_u64().unwrap() as usize;
                    fs::write(&part, &bytes[..cut])?;
                    let mut i = 0;
                    let mut exact = true;
                    let p = scan_prefix(&part, |b| {
                        exact &= batches.get(i) == Some(b);
                        i += 1;
                    })?;
                    row["rust"] = json!(i);
                    row["rust_original"] = json!(exact);
                    row["rust_equal"] = json!(exact && row["expected"] == i);
                    row["stop"] = json!(p.stop_reason);
                    row["complete"] = json!(p.complete);
                    passed &= row["rust_equal"] == true
                        && row["python_original"] == true
                        && p.complete == (cut == bytes.len());
                    if row["cut"] == "chunk body" && p.batches > 0 {
                        report["rewrite"] = recover(&part, &dir.join("rewritten.mcap"))?;
                    }
                    report["runs"].as_array_mut().unwrap().push(row);
                }
                Ok(passed)
            },
        )?;
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rewrite_is_a_new_complete_file_with_provenance() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("recover-test-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let src = dir.join("source");
        let dst = dir.join("dest");
        let mut w = SampleWriter::create(
            &src,
            &Session {
                source: "original".into(),
            },
            16384,
        )?;
        w.write(&crate::batch(1, 0))?;
        w.finish()?;
        let mut bytes = fs::read(&src)?;
        bytes.truncate(bytes.len() - 8);
        fs::write(&src, &bytes)?;
        let p = scan_prefix(&src, |_| {})?;
        assert!(!p.complete);
        recover(&src, &dst)?;
        assert_eq!(
            tracelab_core::record::read_recording(&dst)?.0.source,
            format!("recovered: original; stop={}; last_seq=1", p.stop_reason)
        );
        assert!(recover(&src, &dst).is_err());
        assert_eq!(fs::read(&src)?, bytes);
        assert_eq!(scan_samples(&dst, |_| Ok(()))?.samples, 1250);
        fs::remove_dir_all(dir)
    }
}
