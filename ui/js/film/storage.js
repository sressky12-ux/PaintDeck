import { create, validate } from "./project.js";

let db;
export async function open() {
  db = await new Promise((resolve, reject) => {
    const req = indexedDB.open("paintdeck-film", 1);
    req.onupgradeneeded = () => {
      req.result.createObjectStore("projects");
      req.result.createObjectStore("media");
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}
function read(store, operation) {
  return new Promise((resolve, reject) => {
    const req = operation(db.transaction(store).objectStore(store));
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}
export const projects = () => read("projects", (s) => s.getAll());
export const media = (key) => read("media", (s) => s.get(key));

// 同一筆交易一起寫入新素材與專案。其他分頁先存過，拒絕覆寫，保留未存修改供另存。
export function write(project, revision, blobs) {
  validate(project);
  return new Promise((resolve, reject) => {
    const tx = db.transaction(["projects", "media"], "readwrite");
    const store = tx.objectStore("projects");
    const req = store.get(project.id);
    let conflict = false, missing = false;
    req.onsuccess = () => {
      if ((req.result?.revision ?? 0) !== revision) {
        conflict = true;
        tx.abort();
        return;
      }
      // 跨分頁另存副本時，原作品可能已刪除。不能建立指向失效素材的副本。
      const media = tx.objectStore("media");
      const known = req.result ? mediaIds(req.result.project) : new Set();
      for (const key of mediaIds(project)) {
        if (known.has(key) || blobs.has(key)) continue;
        const check = media.getKey(key);
        check.onsuccess = () => {
          if (check.result === undefined && !missing) {
            missing = true;
            tx.abort();
          }
        };
      }
      for (const [id, blob] of blobs) media.put(blob, id);
      store.put({ project, revision: revision + 1, updated: Date.now() }, project.id);
    };
    tx.oncomplete = () => resolve(revision + 1);
    tx.onabort = () => reject(missing ? Error("素材已不存在，無法儲存作品") : conflict ? Error("另一頁已存檔，請另存副本") : tx.error || Error("寫入失敗"));
  });
}

// 另存副本會共用素材 ID。只回收這部作品持有且其他作品都沒用到的檔案。
function mediaIds(project) {
  const keys = new Set();
  for (const shot of project.shots)
    for (const asset of shot.assets || []) keys.add(asset.id);
  if (project.music) keys.add(project.music.id);
  return keys;
}

export function removeProject(id, revision) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(["projects", "media"], "readwrite");
    const projects = tx.objectStore("projects");
    const media = tx.objectStore("media");
    let next, failure;
    tx.oncomplete = () => resolve(next);
    tx.onabort = () => reject(failure || tx.error || Error("刪除作品失敗"));
    const current = projects.get(id);
    current.onsuccess = () => {
      if (!current.result || current.result.revision !== revision) {
        failure = Error("作品已在其他分頁修改或刪除，請重新整理");
        tx.abort();
        return;
      }
      const unused = mediaIds(current.result.project);
      projects.delete(id);
      const scan = projects.openCursor();
      scan.onsuccess = () => {
        const cursor = scan.result;
        if (cursor) {
          const row = cursor.value;
          if (!next || row.updated > next.updated) next = row;
          for (const key of mediaIds(row.project)) unused.delete(key);
          cursor.continue();
          return;
        }
        for (const key of unused) media.delete(key);
        if (!next) {
          next = { project: create("未命名作品"), revision: 1, updated: Date.now() };
          projects.add(next, next.project.id);
        }
      };
    };
  });
}
