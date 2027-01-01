//! 手動匯入圖庫。掃描和匯入共用驗證、參數解析與重複檢查。
use super::super::{bad, blocking, internal, ok, ApiError, ApiResult, Body, Shared};
use super::out_path;
use crate::{db::Row, imgmeta};
use axum::extract::{FromRequest, Multipart, Request, State};
use axum::http::header;
use base64::prelude::*;
use image::{DynamicImage, ImageFormat, ImageReader};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

const MAX_IMAGES: usize = 2000;
const IMPORT_DIR: &str = "AnimaWeb/import";
static IMPORT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
    paths: Vec<String>,
    recursive: bool,
    copy: CopyMode,
    tag: Option<String>,
    preview: bool,
    pick_files: bool,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum CopyMode {
    #[default]
    Auto,
    Always,
}

struct Source {
    name: String,
    data: SourceData,
}

enum SourceData {
    Local(PathBuf),
    Upload {
        index: usize,
        bytes: axum::body::Bytes,
    },
}

#[derive(Default)]
struct Batch {
    sources: Vec<Source>,
    rejected: Vec<Value>,
    count: usize,
}

impl Batch {
    fn count_image(&mut self) -> Result<(), ApiError> {
        self.count += 1;
        if self.count > MAX_IMAGES {
            return Err(bad("單次最多匯入 2000 張圖片"));
        }
        Ok(())
    }

    fn add_file(&mut self, path: PathBuf) -> Result<(), ApiError> {
        let name = path.to_string_lossy().into_owned();
        if format(&path).is_some() {
            self.count_image()?;
            self.sources.push(Source {
                name,
                data: SourceData::Local(path),
            });
        } else {
            self.rejected
                .push(problem(&name, "只支援 PNG、JPEG、WebP 圖片"));
        }
        Ok(())
    }
}

fn problem(path: &str, why: impl ToString) -> Value {
    json!({"path": path, "why": why.to_string()})
}

fn format(path: &Path) -> Option<ImageFormat> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::WebP),
        _ => None,
    }
}

fn safe_path(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\0')
        && !["\\\\?\\", "\\\\.\\", "//?/", "//./"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        && !name
            .split(['/', '\\'])
            .any(|part| part.trim_end_matches(' ') == "..")
        && !Path::new(name).components().any(|part| match part {
            Component::ParentDir => true,
            Component::Normal(name) => cfg!(windows) && name.to_string_lossy().contains(':'),
            _ => false,
        })
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn collect_paths(options: &Options) -> Result<Batch, ApiError> {
    if options.paths.iter().any(|path| !safe_path(path)) {
        return Err(bad("路徑無效，不可包含 .. 或特殊裝置路徑"));
    }
    let mut batch = Batch::default();
    let mut dirs = Vec::new();
    for name in &options.paths {
        let path = PathBuf::from(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !is_link(&meta) && meta.is_file() => batch.add_file(path)?,
            Ok(meta) if !is_link(&meta) && meta.is_dir() => dirs.push(path),
            Ok(_) => batch.rejected.push(problem(name, "請指定一般檔案或資料夾")),
            Err(e) => batch.rejected.push(problem(name, e)),
        }
    }
    let mut visited = HashSet::new();
    while let Some(dir) = dirs.pop() {
        match fs::canonicalize(&dir) {
            Ok(path) if !visited.contains(&path) => {
                visited.insert(path);
            }
            Ok(_) => continue,
            Err(e) => {
                batch.rejected.push(problem(&dir.to_string_lossy(), e));
                continue;
            }
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                batch.rejected.push(problem(&dir.to_string_lossy(), e));
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    batch.rejected.push(problem(&dir.to_string_lossy(), e));
                    continue;
                }
            };
            let path = entry.path();
            if !safe_path(&path.to_string_lossy()) {
                batch
                    .rejected
                    .push(problem(&path.to_string_lossy(), "路徑無效"));
                continue;
            }
            match fs::symlink_metadata(&path) {
                Ok(meta) if !is_link(&meta) && meta.is_file() => batch.add_file(path)?,
                Ok(meta) if !is_link(&meta) && meta.is_dir() => {
                    if options.recursive {
                        dirs.push(path);
                    }
                }
                Ok(_) => batch
                    .rejected
                    .push(problem(&path.to_string_lossy(), "略過連結或特殊檔案")),
                Err(e) => batch.rejected.push(problem(&path.to_string_lossy(), e)),
            }
        }
    }
    batch.sources.sort_by(|a, b| a.name.cmp(&b.name));
    batch
        .rejected
        .sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(batch)
}

async fn read_upload(mut form: Multipart) -> Result<(Batch, Options), ApiError> {
    let mut batch = Batch::default();
    let mut options = Options::default();
    let mut index = 0;
    while let Some(field) = form.next_field().await.map_err(multipart_error)? {
        let Some(name) = field.file_name().map(str::to_owned) else {
            if field.name() == Some("tag") {
                let text = field.text().await.map_err(multipart_error)?;
                let tag = text.trim();
                if tag.chars().count() > 80 {
                    return Err(bad("匯入標籤最多 80 個字"));
                }
                options.tag = (!tag.is_empty()).then(|| tag.to_owned());
            }
            continue;
        };
        batch.count_image()?;
        let part_index = index;
        index += 1;
        if !safe_path(&name) || name.contains(['/', '\\', ':']) {
            batch.rejected.push(problem(&name, "上傳檔名不可包含路徑"));
        } else if format(Path::new(&name)).is_none() {
            batch
                .rejected
                .push(problem(&name, "只支援 PNG、JPEG、WebP 圖片"));
        } else {
            batch.sources.push(Source {
                name,
                data: SourceData::Upload {
                    index: part_index,
                    bytes: field.bytes().await.map_err(multipart_error)?,
                },
            });
        }
    }
    Ok((batch, options))
}

fn multipart_error(e: axum::extract::multipart::MultipartError) -> ApiError {
    ApiError(e.status(), e.body_text())
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct Location {
    subfolder: String,
    filename: String,
}

impl Location {
    fn from_relative(path: &Path) -> Option<Self> {
        Some(Self {
            subfolder: path.parent()?.to_str()?.replace('\\', "/"),
            filename: path.file_name()?.to_str()?.to_owned(),
        })
    }

    fn key(&self) -> Self {
        if cfg!(windows) {
            Self {
                subfolder: self.subfolder.replace('\\', "/").to_lowercase(),
                filename: self.filename.to_lowercase(),
            }
        } else {
            self.clone()
        }
    }

    fn path(&self, app: &Shared) -> PathBuf {
        let row = Row::from_iter([
            ("subfolder".into(), json!(self.subfolder)),
            ("filename".into(), json!(self.filename)),
        ]);
        out_path(&app.paths, &row)
    }
}

type Hash = [u8; 32];

struct Catalog<'a> {
    app: &'a Shared,
    output: Option<PathBuf>,
    rows: HashMap<Location, i64>,
    hashes: Option<HashMap<Hash, Location>>,
    date: String,
}

impl<'a> Catalog<'a> {
    fn new(app: &'a Shared) -> Result<Self, ApiError> {
        let rows = app.db.q(
            "SELECT id, subfolder, filename FROM images WHERE deleted=0 ORDER BY id",
            [],
        )?;
        let rows = rows
            .into_iter()
            .filter_map(|row| {
                let location = Location {
                    subfolder: row["subfolder"].as_str()?.to_owned(),
                    filename: row["filename"].as_str()?.to_owned(),
                };
                Some((location.key(), row["id"].as_i64()?))
            })
            .collect();
        Ok(Self {
            app,
            output: fs::canonicalize(&app.paths.output).ok(),
            rows,
            hashes: None,
            date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        })
    }

    fn copy_matches(&mut self, hash: &Hash) -> Result<Option<Location>, ApiError> {
        if self.hashes.is_none() {
            self.hashes = Some(self.index_copies()?);
        }
        Ok(self
            .hashes
            .as_ref()
            .and_then(|hashes| hashes.get(hash))
            .cloned())
    }

    fn index_copies(&self) -> Result<HashMap<Hash, Location>, ApiError> {
        let mut hashes = HashMap::new();
        let Some(root) = self.output.as_deref() else {
            return Ok(hashes);
        };
        let Some(imports) = import_directory(root, IMPORT_DIR, false)? else {
            return Ok(hashes);
        };
        let mut dirs = vec![imports];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).map_err(internal)? {
                let entry = entry.map_err(internal)?;
                let path = entry.path();
                let meta = fs::symlink_metadata(&path).map_err(internal)?;
                if is_link(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    dirs.push(path);
                } else if meta.is_file() && format(&path).is_some() {
                    let Some(location) = path
                        .strip_prefix(root)
                        .ok()
                        .and_then(Location::from_relative)
                    else {
                        continue;
                    };
                    let mut digest = Sha256::new();
                    io::copy(&mut File::open(path).map_err(internal)?, &mut digest)
                        .map_err(internal)?;
                    let matching = hashes
                        .entry(digest.finalize().into())
                        .or_insert_with(|| location.clone());
                    if self.rows.contains_key(&location.key())
                        && !self.rows.contains_key(&matching.key())
                    {
                        *matching = location;
                    }
                }
            }
        }
        Ok(hashes)
    }

    fn destination(&mut self, filename: &str, bytes: &[u8]) -> Result<Location, ApiError> {
        let subfolder = format!("{IMPORT_DIR}/{}", self.date);
        if self.output.is_none() {
            fs::create_dir_all(&self.app.paths.output).map_err(internal)?;
            self.output = Some(fs::canonicalize(&self.app.paths.output).map_err(internal)?);
        }
        import_directory(self.output.as_ref().unwrap(), &subfolder, true)?;
        let (stem, ext) = filename.rsplit_once('.').ok_or_else(|| bad("沒有副檔名"))?;
        for n in 0.. {
            let filename = if n == 0 {
                filename.to_owned()
            } else {
                format!("{stem}_{n}.{ext}")
            };
            let location = Location {
                subfolder: subfolder.clone(),
                filename,
            };
            if self.rows.contains_key(&location.key()) {
                continue;
            }
            let path = location.path(self.app);
            if path.symlink_metadata().is_ok() {
                continue;
            }
            let mut file = match File::create_new(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(internal(e)),
            };
            let written = file.write_all(bytes);
            drop(file);
            if let Err(e) = written {
                return Err(rollback_copy(&path, internal(e)));
            }
            return Ok(location);
        }
        unreachable!()
    }
}

// 逐層檢查，避免複製到指向 output 外的符號連結或 junction。
fn import_directory(
    root: &Path,
    relative: &str,
    create: bool,
) -> Result<Option<PathBuf>, ApiError> {
    let mut dir = root.to_owned();
    for name in relative.split('/') {
        dir.push(name);
        if create {
            match fs::create_dir(&dir) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(internal(e)),
            }
        }
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() && !is_link(&meta) => (),
            Ok(_) => return Err(bad("匯入目的地必須是 output 內的一般資料夾")),
            Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
            Err(e) => return Err(internal(e)),
        }
    }
    Ok(Some(dir))
}

fn rollback_copy(path: &Path, error: ApiError) -> ApiError {
    match fs::remove_file(path) {
        Ok(()) => error,
        Err(e) => internal(format!("{}，清理未完成的副本時發生錯誤：{e}", error.1)),
    }
}

struct Candidate {
    image: DynamicImage,
    params: Option<Value>,
    source: Option<&'static str>,
    relative: Option<Location>,
    matched: Option<Location>,
    dup: Option<i64>,
    hash: Option<Hash>,
}

fn inspect(
    catalog: &mut Catalog<'_>,
    source: &Source,
    bytes: &[u8],
    relative: Option<Location>,
    options: &Options,
) -> Result<Candidate, ApiError> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| bad(e.to_string()))?;
    if reader.format() != format(Path::new(&source.name)) {
        return Err(bad("檔案內容和圖片格式不符"));
    }
    // 解碼整張圖才能拒絕有正確標頭、像素資料損毀的檔案。
    let image = reader
        .decode()
        .map_err(|e| bad(format!("圖片無法解碼：{e}")))?;
    let found = imgmeta::read_found(bytes);
    let source = found.as_ref().map(|found| found.source);
    let params = found.and_then(|found| found.params);
    let mut dup = relative
        .as_ref()
        .and_then(|location| catalog.rows.get(&location.key()).copied());
    let copy = relative.is_none() || options.copy == CopyMode::Always;
    let hash = (dup.is_none() && copy).then(|| Sha256::digest(bytes).into());
    let matched = hash
        .as_ref()
        .map(|hash| catalog.copy_matches(hash))
        .transpose()?
        .flatten();
    if let Some(location) = &matched {
        dup = catalog.rows.get(&location.key()).copied();
    }
    Ok(Candidate {
        image,
        params,
        source,
        relative,
        matched,
        dup,
        hash,
    })
}

fn thumbnail(image: &DynamicImage) -> Result<String, ApiError> {
    let image = image.thumbnail(96, 96).into_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 75)
        .encode_image(&image)
        .map_err(internal)?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        BASE64_STANDARD.encode(jpeg)
    ))
}

fn preview(
    source: &Source,
    candidate: Candidate,
    bytes: &[u8],
    options: &Options,
) -> Result<Value, ApiError> {
    let in_output = candidate.relative.is_some();
    let mut item = json!({
        "path": source.name, "in_output": in_output, "size": bytes.len(),
        "width": candidate.image.width(), "height": candidate.image.height(),
    });
    if let Some(params) = candidate.params {
        item["params"] = params;
    }
    if let Some(source) = candidate.source {
        item["source"] = json!(source);
    }
    if let Some(id) = candidate.dup {
        item["dup_of"] = json!(id);
    }
    match &source.data {
        SourceData::Local(_) if options.preview => {
            item["thumbnail"] = json!(thumbnail(&candidate.image)?);
        }
        SourceData::Upload { index, .. } => item["index"] = json!(index),
        _ => (),
    }
    if candidate.dup.is_none() && (candidate.matched.is_some() || options.copy == CopyMode::Always)
    {
        item["will_copy"] = json!(candidate.matched.is_none());
    }
    Ok(item)
}

fn register(
    catalog: &mut Catalog<'_>,
    source: &Source,
    candidate: Candidate,
    bytes: &[u8],
    tag: Option<&str>,
) -> Result<(bool, i64), ApiError> {
    if let Some(id) = candidate.dup {
        return Ok((false, id));
    }
    let mut params = candidate.params.unwrap_or_else(|| json!({}));
    if let Some(tag) = tag {
        params["tag"] = json!(tag);
    }
    let info = json!({
        "mode": "import", "idea": "匯入",
        "prompt": params.get("prompt_resolved").and_then(Value::as_str).filter(|s| !s.is_empty())
            .or_else(|| params["prompt"].as_str()).unwrap_or_default(),
        "negative": params["negative"].as_str().unwrap_or_default(),
        "seed": params["seed"], "width": candidate.image.width(), "height": candidate.image.height(),
    });
    let (location, copied) = match candidate
        .matched
        .or(candidate.relative.filter(|_| candidate.hash.is_none()))
    {
        Some(location) => (location, false),
        None => {
            let filename = Path::new(&source.name)
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| bad("檔名無效"))?;
            (catalog.destination(filename, bytes)?, true)
        }
    };
    let (id, inserted) = catalog
        .app
        .db
        .add_image_with_status(
            &location.filename,
            &location.subfolder,
            "output",
            &info,
            &params,
            None,
        )
        .map_err(|e| {
            if copied {
                rollback_copy(&location.path(catalog.app), e.into())
            } else {
                e.into()
            }
        })?;
    catalog.rows.insert(location.key(), id);
    if let (Some(hash), Some(hashes)) = (candidate.hash, &mut catalog.hashes) {
        hashes.insert(hash, location);
    }
    Ok((inserted, id))
}

fn process(app: &Shared, batch: Batch, options: &Options, scan: bool) -> ApiResult {
    let _guard = IMPORT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut catalog = Catalog::new(app)?;
    let mut items = Vec::new();
    let mut dup = Vec::new();
    let mut rejected = batch.rejected;
    for source in batch.sources {
        let result = (|| {
            let local_bytes;
            let mut relative = None;
            let bytes = match &source.data {
                SourceData::Upload { bytes, .. } => bytes.as_ref(),
                SourceData::Local(path) => {
                    let canonical = fs::canonicalize(path).map_err(|e| bad(e.to_string()))?;
                    if !fs::metadata(&canonical).is_ok_and(|meta| meta.is_file()) {
                        return Err(bad("請指定一般圖片檔案"));
                    }
                    relative = catalog
                        .output
                        .as_ref()
                        .and_then(|root| canonical.strip_prefix(root).ok())
                        .and_then(Location::from_relative);
                    local_bytes = fs::read(canonical).map_err(|e| bad(e.to_string()))?;
                    &local_bytes
                }
            };
            let candidate = inspect(&mut catalog, &source, bytes, relative, options)?;
            if scan {
                items.push(preview(&source, candidate, bytes, options)?);
            } else {
                let (added, id) = register(
                    &mut catalog,
                    &source,
                    candidate,
                    bytes,
                    options.tag.as_deref(),
                )?;
                let entry = json!({"id": id, "path": source.name});
                if added {
                    items.push(entry);
                } else {
                    dup.push(entry);
                }
            }
            Ok::<_, ApiError>(())
        })();
        if let Err(e) = result {
            rejected.push(problem(&source.name, e.1));
        }
    }
    if scan {
        ok(json!({"items": items, "skipped": rejected}))
    } else {
        ok(json!({"imported": items, "dup": dup, "failed": rejected}))
    }
}

async fn path_request(app: Shared, mut options: Options, scan: bool) -> ApiResult {
    blocking(move || {
        if options.pick_files {
            if !scan || !options.paths.is_empty() {
                return Err(bad("選檔只適用於掃描，請將 paths 留空"));
            }
            options.paths = pick_files()?;
        }
        let batch = collect_paths(&options)?;
        process(&app, batch, &options, scan)
    })
    .await
}

#[cfg(windows)]
fn pick_files() -> Result<Vec<String>, ApiError> {
    Ok(rfd::FileDialog::new()
        .set_title("選擇要匯入的圖片")
        .add_filter("PNG、JPEG、WebP", &["png", "jpg", "jpeg", "webp"])
        .pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect())
}

#[cfg(not(windows))]
fn pick_files() -> Result<Vec<String>, ApiError> {
    Err(bad("請使用瀏覽器的選檔視窗"))
}

pub(crate) async fn import_scan(State(app): State<Shared>, request: Request) -> ApiResult {
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("multipart/form-data"))
    {
        let form = Multipart::from_request(request, &app)
            .await
            .map_err(|e| bad(e.body_text()))?;
        let (batch, options) = read_upload(form).await?;
        return blocking(move || process(&app, batch, &options, true)).await;
    }
    let Body(body) = Body::from_request(request, &app).await?;
    path_request(
        app,
        serde_json::from_value(body).map_err(|e| bad(e.to_string()))?,
        true,
    )
    .await
}

pub(crate) async fn import_paths(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    path_request(
        app,
        serde_json::from_value(body).map_err(|e| bad(e.to_string()))?,
        false,
    )
    .await
}

pub(crate) async fn import_upload(State(app): State<Shared>, form: Multipart) -> ApiResult {
    let (batch, options) = read_upload(form).await?;
    blocking(move || process(&app, batch, &options, false)).await
}
