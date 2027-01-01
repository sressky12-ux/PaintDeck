import { $, el, api, toast } from "./util.js";

const IMPORT = "/api/gallery/import";
const SCAN = IMPORT + "/scan";
const formOf = (files, tag) => {
  const body = new FormData();
  if (tag) body.append("tag", tag);
  for (const file of files) body.append("files", file);
  return { method: "POST", body, timeout: 0 };
};

export function initGalleryImport(reload) {
  const F = (id) => $("#galImport" + id);
  const dialog = F("Dialog"), list = F("List"), status = F("Status"), submit = F("Submit");
  const pickFiles = F("PickFiles"), pickDir = F("PickDir"), close = F("Close");
  const recursive = F("Recursive");
  const tagInput = F("Tag"), copyAlways = F("CopyAlways"), optsNote = F("OptsNote");
  const nativeFiles = window.animaDesktop && /Windows/i.test(navigator.userAgent);
  let rows = [], objectUrls = [], busy = false, dragDepth = 0;
  let lastScanOptions = null, lastScanIsUpload = false;

  function importOpts() {
    const tag = tagInput?.value.trim() || "";
    const copy = copyAlways?.checked;
    return {
      ...(tag ? { tag } : {}),
      ...(copy ? { copy: "always" } : {}),
    };
  }

  function syncOptsNote() {
    if (!optsNote) return;
    if (lastScanIsUpload && copyAlways?.checked) {
      optsNote.textContent = "透過瀏覽器上傳的檔案一定會複製進匯入資料夾。";
      optsNote.hidden = false;
    } else {
      optsNote.textContent = "";
      optsNote.hidden = true;
    }
  }

  function updateButtons() {
    pickFiles.disabled = pickDir.disabled = recursive.disabled = close.disabled = busy;
    if (tagInput) tagInput.disabled = busy;
    if (copyAlways) copyAlways.disabled = busy;
    submit.disabled = busy || !rows.some(({ check }) => check.checked);
    syncOptsNote();
  }

  function clearPreview() {
    for (const url of objectUrls) URL.revokeObjectURL(url);
    objectUrls = [];
    rows = [];
    list.replaceChildren();
    F("Issues").replaceChildren();
  }

  function showIssues(title, issues) {
    F("Issues").replaceChildren();
    if (!issues.length) return;
    F("Issues").append(el("details", {},
      el("summary", {}, `${title} ${issues.length} 張／項`),
      el("ul", {}, issues.map(({ path, why }) => el("li", {}, `${path}：${why}`)))));
  }

  async function scan(options, files) {
    if (busy) return;
    if (!dialog.open) dialog.showModal();
    clearPreview();
    busy = true;
    updateButtons();
    lastScanOptions = files ? null : { ...options };
    lastScanIsUpload = !!files;
    status.textContent = "正在掃描圖片…";
    try {
      const { items, skipped } = await api(SCAN, files ? formOf(files) : {
        json: { ...options, ...importOpts(), preview: true }, timeout: 0,
      });
      for (const item of items) {
        const file = files?.[item.index];
        const name = file?.webkitRelativePath || item.path;
        let src = item.thumbnail;
        if (file) {
          src = URL.createObjectURL(file);
          objectUrls.push(src);
        }
        const check = el("input", { type: "checkbox", onchange: updateButtons });
        check.checked = item.dup_of == null;
        rows.push({ check, path: item.path, file });
        const tag = item.dup_of != null ? "已在圖庫"
          : (item.will_copy ?? !item.in_output) ? "會複製" : "原地登記";
        const params = item.params;
        const prompt = params?.prompt_resolved || params?.prompt || "";
        list.append(el("label", { class: "gal-import-row" }, check,
          el("img", { src, alt: "", loading: "lazy" }),
          el("span", {}, el("span", { title: name }, name),
            el("span", { class: "muted" }, `${tag} · ${item.width} × ${item.height}`),
            prompt && el("span", { title: prompt }, prompt))));
      }
      status.textContent = items.length ? `找到 ${items.length} 張圖片。勾選要匯入的圖片。` : "沒有可預覽的圖片。";
      showIssues("略過", skipped);
    } catch (e) {
      status.textContent = e.message;
    } finally {
      busy = false;
      updateButtons();
    }
  }

  $("#galImport").onclick = () => {
    status.textContent = "選擇 PNG、JPEG 或 WebP 圖片，也可以把檔案拖進圖庫。";
    dialog.showModal();
  };
  dialog.addEventListener("cancel", (e) => { if (busy) e.preventDefault(); });
  dialog.addEventListener("close", () => {
    clearPreview();
    lastScanOptions = null;
    lastScanIsUpload = false;
    if (tagInput) tagInput.value = "";
    if (copyAlways) copyAlways.checked = false;
    updateButtons();
  });
  if (tagInput) tagInput.addEventListener("input", syncOptsNote);
  if (copyAlways) copyAlways.addEventListener("change", () => {
    syncOptsNote();
    if (rows.length && lastScanOptions && !lastScanIsUpload && !busy) scan(lastScanOptions);
  });
  close.onclick = () => dialog.close();
  pickFiles.onclick = () => nativeFiles ? scan({ pick_files: true }) : F("Files").click();
  pickDir.onclick = async () => {
    if (!window.animaDesktop) return F("Dir").click();
    busy = true;
    updateButtons();
    let path;
    try {
      ({ path } = await api("/api/setup/pick_folder", {
        json: { title: "選擇要匯入的資料夾" }, headers: { "X-Anima-Setup": "1" }, timeout: 0,
      }));
    } catch (e) {
      status.textContent = e.message;
    } finally {
      busy = false;
      updateButtons();
    }
    if (path) scan({ paths: [path], recursive: recursive.checked });
  };
  for (const input of [F("Files"), F("Dir")]) input.onchange = () => {
    const files = [...input.files].filter((file) => recursive.checked || file.webkitRelativePath.split("/").length <= 2);
    input.value = "";
    if (files.length) scan({}, files);
    else {
      clearPreview();
      updateButtons();
      status.textContent = "沒有找到圖片。可以勾選「包含子資料夾」後再選一次。";
    }
  };

  submit.onclick = async () => {
    const selected = rows.filter(({ check }) => check.checked);
    if (busy || !selected.length) return;
    busy = true;
    updateButtons();
    status.textContent = "正在匯入圖片…";
    try {
      const files = selected.filter(({ file }) => file).map(({ file }) => file);
      const result = files.length
        ? await api(IMPORT + "/upload", formOf(files, importOpts().tag))
        : await api(IMPORT, { json: { paths: selected.map(({ path }) => path), ...importOpts() }, timeout: 0 });
      const summary = `已匯入 ${result.imported.length} 張，重複 ${result.dup.length} 張，失敗 ${result.failed.length} 張`;
      reload();
      clearPreview();
      if (result.failed.length) {
        status.textContent = summary;
        showIssues("匯入失敗", result.failed);
      } else {
        dialog.close();
        toast(summary, "ok");
      }
    } catch (e) {
      status.textContent = e.message;
    } finally {
      busy = false;
      updateButtons();
    }
  };

  const gallery = $("#page-gallery");
  const hasFiles = (e) => e.dataTransfer.types.includes("Files");
  gallery.addEventListener("dragenter", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth++;
    gallery.classList.add("gal-import-drop");
  });
  gallery.addEventListener("dragover", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = busy ? "none" : "copy";
  });
  gallery.addEventListener("dragleave", (e) => {
    if (!hasFiles(e)) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (!dragDepth) gallery.classList.remove("gal-import-drop");
  });
  gallery.addEventListener("drop", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth = 0;
    gallery.classList.remove("gal-import-drop");
    const files = [...e.dataTransfer.files];
    if (files.length) scan({}, files);
  });
}
