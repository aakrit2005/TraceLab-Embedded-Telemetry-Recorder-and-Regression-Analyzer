use serde_json::{json, Value};
use std::{env, fs::File, io, path::PathBuf};
use tauri::{ipc::Response, State};
use tracelab_bench::{frame, linux};

struct Recording(PathBuf);

#[tauri::command]
async fn query_window(
    recording: State<'_, Recording>,
    request_id: u32,
    stream: u16,
    start_us: u64,
    end_us: u64,
    max_points: usize,
) -> Result<Response, String> {
    let file = recording.inner().0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        frame::query(&file, request_id, stream, start_us, end_us, max_points)
    })
    .await
    .map_err(|e| e.to_string())?
    .map(|f| Response::new(f.bytes))
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_results(recording: State<'_, Recording>, mut report: Value) -> Result<String, String> {
    let plots = report["plots"]
        .as_u64()
        .filter(|&n| matches!(n, 1 | 4))
        .ok_or("invalid plot count")?;
    let dir = PathBuf::from("evidence/0b");
    let rev = linux::command("git", &["rev-parse", "HEAD"]);
    let path = &recording.inner().0;
    let source = dir
        .join(path.file_name().ok_or("invalid recording path")?)
        .with_extension("json");
    let capture: Value = serde_json::from_reader(File::open(source).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut vars = json!({});
    for key in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_SESSION_TYPE",
        "GDK_BACKEND",
        "GDK_SCALE",
        "WEBKIT_DISABLE_DMABUF_RENDERER",
        "WEBKIT_DISABLE_COMPOSITING_MODE",
        "LIBGL_ALWAYS_SOFTWARE",
    ] {
        if let Ok(value) = env::var(key) {
            vars[key] = json!(value);
        }
    }
    report["step"] = json!("0b.4");
    report["git_revision"] = json!(rev);
    report["release"] = json!(!cfg!(debug_assertions));
    report["machine"] = linux::machine(&dir);
    report["machine"]["storage"]["block_devices"] = json!(linux::command(
        "lsblk",
        &["-dn", "-o", "NAME,TYPE,ROTA,TRAN"]
    ));
    report["capture"] = capture["settings"]["capture"].clone();
    report["recording"] = json!(path);
    report["tauri"] = json!(tauri::VERSION);
    report["webkitgtk"] = json!(tauri::webview_version().map_err(|e| e.to_string())?);
    report["render_env"] = vars;
    let base = format!("chart-{plots}plot-{rev:.12}");
    for n in 0.. {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let file = dir.join(format!("{base}{suffix}.json"));
        match File::create_new(&file) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
            Ok(out) => {
                serde_json::to_writer_pretty(out, &report).map_err(|e| e.to_string())?;
                return Ok(file.display().to_string());
            }
        }
    }
    unreachable!()
}

fn main() {
    let path = env::args_os()
        .nth(1)
        .expect("pass the retained direct MCAP path");
    tauri::Builder::default()
        .manage(Recording(path.into()))
        .invoke_handler(tauri::generate_handler![query_window, save_results])
        .run(tauri::generate_context!())
        .expect("TraceLab desktop measurement failed");
}
