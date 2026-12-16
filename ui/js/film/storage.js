import { validate } from "./project.js";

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
    let conflict = false;
    req.onsuccess = () => {
      if ((req.result?.revision ?? 0) !== revision) {
        conflict = true;
        tx.abort();
        return;
      }
      for (const [id, blob] of blobs) tx.objectStore("media").put(blob, id);
      store.put({ project, revision: revision + 1, updated: Date.now() }, project.id);
    };
    tx.oncomplete = () => resolve(revision + 1);
    tx.onabort = () => reject(conflict ? Error("另一頁已存檔，請另存副本") : tx.error || Error("寫入失敗"));
  });
}
