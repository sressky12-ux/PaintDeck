//! 圖庫 2.0（Phase 1 + Phase 2）整合測試：
//! 涵蓋舊版 schema 遷移與備份、方案 B 收藏防誤刪鎖定、批次跳過、待刪標記 flag、
//! 相簿刪圖保留、篩選與 facets 計數、抽卡堆 batch_id。
use anima_app::db::{Db, GalleryQuery};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Instant;

struct TestStation {
    _dir: tempfile::TempDir,
    app: anima_app::server::Shared,
    base: String,
}

impl TestStation {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let web = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("ui");
        let paths = anima_app::paths::Paths::new(&root, &web, Some(root.join("comfy")));
        let app = anima_app::server::start(paths, "http://127.0.0.1:9")
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(anima_app::server::serve_on(
            anima_app::server::router(app.clone()),
            listener,
        ));
        TestStation {
            _dir: dir,
            app,
            base: format!("http://{addr}"),
        }
    }

    fn seed_image(&self, name: &str, fav: bool, flag: i64, params: Value) -> (i64, PathBuf) {
        let dir = self.app.paths.output.join("AnimaWeb");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, b"fake-png-bytes").unwrap();
        let info = json!({"mode": "txt2img", "prompt": format!("prompt {name}"), "width": 832, "height": 1216});
        let id = self
            .app
            .db
            .add_image(name, "AnimaWeb", "output", &info, &params, None)
            .unwrap();
        if fav {
            self.app
                .db
                .run("UPDATE images SET fav=1 WHERE id=?", [id])
                .unwrap();
        }
        if flag != 0 {
            self.app
                .db
                .run("UPDATE images SET flag=? WHERE id=?", rusqlite::params![flag, id])
                .unwrap();
        }
        (id, file)
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let r = reqwest::get(format!("{}{path}", self.base)).await.unwrap();
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }

    async fn get_q(&self, path: &str, params: &[(&str, &str)]) -> (u16, Value) {
        let r = reqwest::Client::new()
            .get(format!("{}{path}", self.base))
            .query(params)
            .send()
            .await
            .unwrap();
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = reqwest::Client::new()
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }

    async fn delete(&self, path: &str) -> (u16, Value) {
        let r = reqwest::Client::new()
            .delete(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        let code = r.status().as_u16();
        (code, r.json().await.unwrap_or(Value::Null))
    }
}

#[test]
fn legacy_schema_migrates_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("anima.db");
    {
        let c = rusqlite::Connection::open(&db_path).unwrap();
        c.execute_batch(
            "CREATE TABLE images (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               filename TEXT NOT NULL, subfolder TEXT NOT NULL DEFAULT '', type TEXT NOT NULL DEFAULT 'output',
               mode TEXT, prompt TEXT, negative TEXT, seed INTEGER, width INTEGER, height INTEGER,
               params TEXT, job TEXT, created REAL, fav INTEGER DEFAULT 0, deleted INTEGER DEFAULT 0,
               idea TEXT, trashed REAL
             );
             CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             INSERT INTO images(filename, subfolder, mode, prompt, params, created, fav, deleted)
               VALUES('old_fav.png', 'AnimaWeb', 'txt2img', 'sunset', '{}', 100.0, 1, 0),
                     ('old_plain.png', 'AnimaWeb', 'txt2img', 'moon', '{}', 101.0, 0, 0);",
        )
        .unwrap();
    }

    let db = Db::open(&db_path).unwrap();
    let bak_path = dir.path().join("anima.db.pre_g2.bak");
    assert!(bak_path.is_file(), "舊資料庫遷移前應建立 .pre_g2.bak 備份");
    assert!(std::fs::metadata(&bak_path).unwrap().len() > 0);

    let ver = db
        .q1("SELECT v FROM meta WHERE k='schema_version'", [])
        .unwrap()
        .unwrap();
    assert_eq!(ver["v"], json!("2"));

    let (total, items) = db.gallery(&Default::default()).unwrap();
    assert_eq!(total, 2);
    assert_eq!(items[0]["filename"], json!("old_plain.png"));
    assert_eq!(items[0]["flag"], json!(0));
    assert_eq!(items[0]["batch_id"], Value::Null);
    assert_eq!(items[1]["filename"], json!("old_fav.png"));
    assert_eq!(items[1]["fav"], json!(1));
    assert_eq!(items[1]["flag"], json!(0));

    // 重開為冪等，不覆蓋已存在的備份檔
    std::fs::write(&bak_path, b"keep-original-backup").unwrap();
    drop(db);
    let db2 = Db::open(&db_path).unwrap();
    assert_eq!(std::fs::read(&bak_path).unwrap(), b"keep-original-backup");
    assert_eq!(db2.gallery(&Default::default()).unwrap().0, 2);
}

#[tokio::test]
async fn single_delete_blocks_fav_until_unfavorited() {
    let st = TestStation::start().await;
    let (id, file) = st.seed_image("fav_lock.png", true, 0, json!({}));

    let (code, body) = st.delete(&format!("/api/image/{id}")).await;
    assert_eq!(code, 409, "{body}");
    assert!(body["error"].as_str().unwrap_or("").contains("收藏"), "{body}");
    assert!(file.is_file(), "收藏圖不可被搬走");
    assert_eq!(st.app.db.image(id).unwrap().unwrap()["deleted"], json!(0));

    let (code, body) = st.post(&format!("/api/image/{id}"), json!({"fav": false})).await;
    assert_eq!(code, 200, "{body}");

    let (code, body) = st.delete(&format!("/api/image/{id}")).await;
    assert_eq!(code, 200, "{body}");
    assert!(!file.exists(), "取消收藏後原檔應移進回收區");
    assert_eq!(st.app.db.image(id).unwrap().unwrap()["deleted"], json!(1));
}

#[tokio::test]
async fn batch_trash_skips_fav_and_all_fav_returns_200() {
    let st = TestStation::start().await;
    let (a, file_a) = st.seed_image("a.png", true, 0, json!({}));
    let (b, file_b) = st.seed_image("b.png", false, 0, json!({}));
    let (c, file_c) = st.seed_image("c.png", true, 0, json!({}));

    let (code, res) = st
        .post("/api/images/batch", json!({"action": "trash", "ids": [a, b, c]}))
        .await;
    assert_eq!(code, 200, "{res}");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["count"], json!(1));
    assert_eq!(res["skipped"], json!(2));
    let mut skipped: Vec<i64> = res["skipped_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    skipped.sort();
    assert_eq!(skipped, vec![a, c]);
    assert_eq!(res["failed"], json!([]));
    assert!(file_a.is_file() && file_c.is_file());
    assert!(!file_b.exists());
    assert_eq!(st.app.db.image(b).unwrap().unwrap()["deleted"], json!(1));

    // 全收藏批次 → 200 OK、count: 0、skipped: 2
    let (code, res) = st
        .post("/api/images/batch", json!({"action": "trash", "ids": [a, c]}))
        .await;
    assert_eq!(code, 200, "{res}");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["count"], json!(0));
    assert_eq!(res["skipped"], json!(2));
    assert_eq!(res["failed"], json!([]));
    assert_eq!(res["error"], Value::Null);
}

#[tokio::test]
async fn reject_flag_and_fav_mutual_exclusion() {
    let st = TestStation::start().await;
    let (fav_id, _) = st.seed_image("fav.png", true, 0, json!({}));
    let (plain_id, _) = st.seed_image("plain.png", false, 0, json!({}));

    let (code, res) = st
        .post(
            "/api/images/batch",
            json!({"action": "reject", "ids": [fav_id, plain_id]}),
        )
        .await;
    assert_eq!(code, 200, "{res}");
    assert_eq!(res["count"], json!(1));
    assert_eq!(res["skipped"], json!(1));
    assert_eq!(res["skipped_ids"], json!([fav_id]));
    assert_eq!(res["failed"], json!([]));
    assert_eq!(st.app.db.image(fav_id).unwrap().unwrap()["flag"], json!(0));
    assert_eq!(st.app.db.image(plain_id).unwrap().unwrap()["flag"], json!(1));

    // 批次 fav 自動將 flag 清回 0
    let (code, res) = st
        .post("/api/images/batch", json!({"action": "fav", "ids": [plain_id]}))
        .await;
    assert_eq!(code, 200, "{res}");
    let row = st.app.db.image(plain_id).unwrap().unwrap();
    assert_eq!(row["fav"], json!(1));
    assert_eq!(row["flag"], json!(0));

    // 單張對 fav=1 設 flag=1 回 409 Conflict
    let (code, res) = st
        .post(&format!("/api/image/{plain_id}"), json!({"flag": 1}))
        .await;
    assert_eq!(code, 409, "{res}");
    assert_eq!(st.app.db.image(plain_id).unwrap().unwrap()["flag"], json!(0));

    // 取消收藏後可設 flag=1，再透過單張 fav=true 自動清回 0
    assert_eq!(
        st.post(&format!("/api/image/{plain_id}"), json!({"fav": false, "flag": 1}))
            .await
            .0,
        200
    );
    assert_eq!(st.app.db.image(plain_id).unwrap().unwrap()["flag"], json!(1));
    assert_eq!(
        st.post(&format!("/api/image/{plain_id}"), json!({"fav": true}))
            .await
            .0,
        200
    );
    let row = st.app.db.image(plain_id).unwrap().unwrap();
    assert_eq!((row["fav"].clone(), row["flag"].clone()), (json!(1), json!(0)));
}

#[tokio::test]
async fn album_delete_trash_skips_fav_and_keeps_album() {
    let st = TestStation::start().await;
    let (fav_id, fav_file) = st.seed_image("alb_fav.png", true, 0, json!({}));
    let (plain_id, plain_file) = st.seed_image("alb_plain.png", false, 0, json!({}));

    let (code, created) = st
        .post(
            "/api/albums",
            json!({"name": "保護測試相簿", "ids": [fav_id, plain_id]}),
        )
        .await;
    assert_eq!(code, 200, "{created}");
    let album_id = created["album"]["id"].as_i64().unwrap();

    let (code, res) = st
        .delete(&format!("/api/albums/{album_id}?images=trash"))
        .await;
    assert_eq!(code, 200, "{res}");
    assert_eq!(res["ok"], json!(true));
    assert_eq!(res["album_deleted"], json!(false));
    assert_eq!(res["skipped"], json!(1));
    assert_eq!(res["skipped_ids"], json!([fav_id]));
    assert_eq!(res["trashed"], json!(1));
    assert_eq!(res["failed"], json!([]));
    assert!(fav_file.is_file());
    assert!(!plain_file.exists());

    // 相簿仍存在且僅剩收藏圖
    let (code, info) = st.get(&format!("/api/albums/{album_id}")).await;
    assert_eq!(code, 200, "{info}");
    assert_eq!(info["ids"], json!([fav_id]));
}

#[tokio::test]
async fn gallery_filters_and_facets_unfav_rejected() {
    let st = TestStation::start().await;
    let (i1, _) = st.seed_image("f1.png", true, 0, json!({"model": "m1"}));
    let (i2, _) = st.seed_image("f2.png", false, 0, json!({"model": "m1"}));
    let (i3, _) = st.seed_image("f3.png", false, 1, json!({"model": "m1"}));
    let (i4, _) = st.seed_image("f4.png", false, 0, json!({"model": "m1"}));
    st.app
        .db
        .run("UPDATE images SET deleted=1, trashed=1.0 WHERE id=?", [i4])
        .unwrap();

    let ids_of = |v: &Value| -> Vec<i64> {
        let mut out: Vec<i64> = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        out.sort();
        out
    };

    let (code, v) = st.get("/api/gallery?fav=1").await;
    assert_eq!(code, 200);
    assert_eq!(v["total"], json!(1));
    assert_eq!(ids_of(&v), vec![i1]);

    let (code, v) = st.get("/api/gallery?fav=0").await;
    assert_eq!(code, 200);
    assert_eq!(v["total"], json!(2));
    assert_eq!(ids_of(&v), vec![i2, i3]);

    let (code, v) = st.get("/api/gallery?flag=1").await;
    assert_eq!(code, 200);
    assert_eq!(v["total"], json!(1));
    assert_eq!(ids_of(&v), vec![i3]);

    let (code, v) = st.get("/api/gallery?flag=0").await;
    assert_eq!(code, 200);
    assert_eq!(v["total"], json!(2));
    assert_eq!(ids_of(&v), vec![i1, i2]);

    let (code, facets) = st.get("/api/gallery/facets").await;
    assert_eq!(code, 200, "{facets}");
    assert_eq!(facets["alive"], json!(3));
    assert_eq!(facets["trash"], json!(1));
    assert_eq!(facets["fav"], json!(1));
    assert_eq!(facets["unfav"], json!(2));
    assert_eq!(facets["rejected"], json!(1));
}

#[tokio::test]
async fn insert_image_stores_batch_id_and_gallery_returns_it() {
    let st = TestStation::start().await;
    let (b1, _) = st.seed_image("b1.png", false, 0, json!({"_batch": "b_1940abc_123456"}));
    let (b2, _) = st.seed_image("b2.png", false, 0, json!({"_batch": "b_1940abc_123456"}));
    let (solo, _) = st.seed_image("solo.png", false, 0, json!({}));

    let (code, v) = st.get("/api/gallery").await;
    assert_eq!(code, 200, "{v}");
    let items = v["items"].as_array().unwrap();
    let find = |id: i64| items.iter().find(|r| r["id"].as_i64() == Some(id)).unwrap();
    assert_eq!(find(b1)["batch_id"], json!("b_1940abc_123456"));
    assert_eq!(find(b2)["batch_id"], json!("b_1940abc_123456"));
    assert_eq!(find(solo)["batch_id"], Value::Null);
}

#[tokio::test]
async fn trash_and_restore_clears_rejected_flag() {
    let st = TestStation::start().await;
    let (id, _) = st.seed_image("rej_restore.png", false, 1, json!({}));

    let (code, r) = st
        .post("/api/images/batch", json!({"action": "trash", "ids": [id]}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["count"], json!(1));
    let row = st.app.db.image(id).unwrap().unwrap();
    assert_eq!((row["deleted"].clone(), row["flag"].clone()), (json!(1), json!(0)));

    let (code, r) = st
        .post("/api/images/batch", json!({"action": "restore", "ids": [id]}))
        .await;
    assert_eq!(code, 200, "{r}");
    let row = st.app.db.image(id).unwrap().unwrap();
    assert_eq!((row["deleted"].clone(), row["flag"].clone()), (json!(0), json!(0)));
}

#[test]
fn schema_v2_migration_backfills_parent_id_and_model_name() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy_v2.db");
    {
        let c = rusqlite::Connection::open(&db_path).unwrap();
        c.execute_batch(
            "CREATE TABLE images (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               filename TEXT NOT NULL, subfolder TEXT NOT NULL DEFAULT '', type TEXT NOT NULL DEFAULT 'output',
               mode TEXT, prompt TEXT, negative TEXT, seed INTEGER, width INTEGER, height INTEGER,
               params TEXT, job TEXT, created REAL, fav INTEGER DEFAULT 0, deleted INTEGER DEFAULT 0,
               idea TEXT, trashed REAL
             );
             CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             INSERT INTO images(id, filename, subfolder, mode, prompt, params, created, fav, deleted)
               VALUES(1, 'root.png', 'AnimaWeb', 'txt2img', 'sunset seawall', '{\"model\":\"anima-v2.safetensors\"}', 100.0, 0, 0),
                     (2, 'child.png', 'AnimaWeb', 'img2img', 'refined seawall', '{\"model\":\"qwen21.safetensors\",\"family\":\"qwen21\",\"init_image\":\"aw_from_1.png\"}', 101.0, 0, 0),
                     (3, 'grand.png', 'AnimaWeb', 'multiref', 'final seawall', '{\"model\":\"qwen21.safetensors\",\"family\":\"qwen21\",\"refs\":[{\"name\":\"aw_from_2.png\"}]}', 102.0, 0, 0),
                     (4, 'orphan.png', 'AnimaWeb', 'img2img', 'orphan', '{\"init_image\":\"aw_from_999.png\"}', 103.0, 0, 0);",
        )
        .unwrap();
    }

    let db = Db::open(&db_path).unwrap();
    assert_eq!(
        db.q1("SELECT v FROM meta WHERE k='schema_version'", []).unwrap().unwrap()["v"],
        json!("2")
    );
    assert_eq!(
        db.q1("SELECT v FROM meta WHERE k='fts_ready'", []).unwrap().unwrap()["v"],
        json!("1")
    );

    let r1 = db.image(1).unwrap().unwrap();
    assert_eq!(r1["parent_id"], Value::Null);
    assert_eq!(r1["model_name"], json!("anima-v2.safetensors"));
    assert_eq!(r1["family_name"], json!("anima"));

    let r2 = db.image(2).unwrap().unwrap();
    assert_eq!(r2["parent_id"], json!(1));
    assert_eq!(r2["model_name"], json!("qwen21.safetensors"));
    assert_eq!(r2["family_name"], json!("qwen21"));

    let r3 = db.image(3).unwrap().unwrap();
    assert_eq!(r3["parent_id"], json!(2));

    let r4 = db.image(4).unwrap().unwrap();
    assert_eq!(r4["parent_id"], Value::Null);
}

#[tokio::test]
async fn fts5_and_cjk_search_with_exclude_tokens() {
    let st = TestStation::start().await;
    let dir = st.app.paths.output.join("AnimaWeb");
    std::fs::create_dir_all(&dir).unwrap();
    let add = |name: &str, prompt: &str, neg: &str, idea: &str, seed: i64, model: &str| -> i64 {
        std::fs::write(dir.join(name), b"png").unwrap();
        let info = json!({
            "mode": "txt2img",
            "prompt": prompt,
            "negative": neg,
            "idea": idea,
            "seed": seed,
            "width": 832,
            "height": 1216
        });
        st.app
            .db
            .add_image(name, "AnimaWeb", "output", &info, &json!({"model": model}), None)
            .unwrap()
    };

    let i1 = add("s1.png", "cyberpunk skyline at night", "blurry", "海堤 夕陽 完稿", 111111, "anima-pro.safetensors");
    let i2 = add("s2.png", "cybernetic arm study", "lowres", "海堤 草稿", 222222, "anima-pro.safetensors");
    let i3 = add("s3.png", "watercolor garden", "blurry", "花圃 夕陽", 987654321, "moss-v1.safetensors");

    let ids_of = |v: &Value| -> Vec<i64> {
        let mut out: Vec<i64> = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        out.sort();
        out
    };

    // 英文前綴（FTS5）
    let (code, v) = st.get_q("/api/gallery", &[("q", "cyber")]).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(ids_of(&v), vec![i1, i2]);

    // 2 字中文（LIKE 混合檢索）
    let (code, v) = st.get_q("/api/gallery", &[("q", "海堤")]).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(ids_of(&v), vec![i1, i2]);

    // 多詞 AND
    let (code, v) = st.get_q("/api/gallery", &[("q", "海堤 夕陽")]).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(ids_of(&v), vec![i1]);

    // -排除詞
    let (code, v) = st.get_q("/api/gallery", &[("q", "海堤 -草稿")]).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(ids_of(&v), vec![i1]);

    // 種子精確比對
    let (code, v) = st.get_q("/api/gallery", &[("q", "987654321")]).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(ids_of(&v), vec![i3]);
}

#[tokio::test]
async fn lineage_chain_and_cycle_guard() {
    let st = TestStation::start().await;
    let (i1, _) = st.seed_image("l1.png", false, 0, json!({}));
    let (i2, _) = st.seed_image("l2.png", false, 0, json!({"init_image": format!("aw_from_{i1}.png")}));
    let (i3, _) = st.seed_image("l3.png", false, 0, json!({"_parent_id": i2}));
    let (i4, _) = st.seed_image("l4.mp4", false, 0, json!({"comic": {"from": i3}}));
    let (solo, _) = st.seed_image("solo_l.png", false, 0, json!({}));

    // 查鏈中任一節點都回傳整條鏈
    for target in [i1, i2, i3, i4] {
        let (code, res) = st.get(&format!("/api/image/{target}/lineage")).await;
        assert_eq!(code, 200, "{res}");
        assert_eq!(res["root_id"], json!(i1));
        let chain_ids: Vec<i64> = res["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(chain_ids, vec![i1, i2, i3, i4]);
        let last = res["chain"].as_array().unwrap().last().unwrap();
        assert_eq!(last["is_video"], json!(true));
        let first = res["chain"].as_array().unwrap().first().unwrap();
        assert_eq!(first["is_video"], json!(false));
    }

    // 不存在的 id 回 404
    let (code, _) = st.get("/api/image/999999/lineage").await;
    assert_eq!(code, 404);

    // /api/gallery 的 has_lineage 旗標正確
    let (code, v) = st.get("/api/gallery").await;
    assert_eq!(code, 200, "{v}");
    let items = v["items"].as_array().unwrap();
    let has = |id: i64| {
        items
            .iter()
            .find(|r| r["id"].as_i64() == Some(id))
            .unwrap()["has_lineage"]
            .as_bool()
            .unwrap()
    };
    assert!(has(i1) && has(i2) && has(i3) && has(i4));
    assert!(!has(solo));

    // 人工環路（i1.parent_id = i4）：不無窮迴圈且完整回傳 4 節點
    st.app
        .db
        .run("UPDATE images SET parent_id=? WHERE id=?", rusqlite::params![i4, i1])
        .unwrap();
    let (code, res) = st.get(&format!("/api/image/{i2}/lineage")).await;
    assert_eq!(code, 200, "{res}");
    let mut chain_ids: Vec<i64> = res["chain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect();
    chain_ids.sort();
    assert_eq!(chain_ids, vec![i1, i2, i3, i4]);
}

#[tokio::test]
async fn gallery_clean_dry_run_and_execute_protects_fav() {
    let st = TestStation::start().await;
    let (fav_old, fav_file) = st.seed_image("c_fav_old.png", true, 0, json!({}));
    let (unfav_old, _) = st.seed_image("c_unfav_old.png", false, 0, json!({}));
    let (unfav_album, _) = st.seed_image("c_unfav_alb.png", false, 0, json!({}));
    let (unfav_rej, _) = st.seed_image("c_unfav_rej.png", false, 1, json!({}));

    // 讓 fav_old 與 unfav_old 變成超過 7 天前的舊圖
    let old_ts = 1_000_000.0_f64;
    st.app
        .db
        .run("UPDATE images SET created=? WHERE id IN (?,?)", rusqlite::params![old_ts, fav_old, unfav_old])
        .unwrap();

    // 把 unfav_album 與 unfav_rej 放進相簿
    let (code, _) = st
        .post("/api/albums", json!({"name": "保留相簿", "ids": [unfav_album, unfav_rej]}))
        .await;
    assert_eq!(code, 200);

    // 不合法 scope 回 400
    let (code, _) = st
        .post("/api/gallery/clean", json!({"scope": "nuke_all", "dry_run": true}))
        .await;
    assert_eq!(code, 400);

    // 四種 scope 預覽（全部排除 fav_old）
    let (code, r) = st
        .post("/api/gallery/clean", json!({"scope": "all_unfav", "dry_run": true}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["dry_run"], json!(true));
    assert_eq!(r["count"], json!(3));

    let (code, r) = st
        .post("/api/gallery/clean", json!({"scope": "older_than_days", "days": 7, "dry_run": true}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["count"], json!(1));
    assert_eq!(r["sample_ids"], json!([unfav_old]));

    let (code, r) = st
        .post("/api/gallery/clean", json!({"scope": "unclassified_unfav", "dry_run": true}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["count"], json!(1));
    assert_eq!(r["sample_ids"], json!([unfav_old]));

    let (code, r) = st
        .post("/api/gallery/clean", json!({"scope": "rejected", "dry_run": true}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["count"], json!(1));
    assert_eq!(r["sample_ids"], json!([unfav_rej]));

    // 實跑 rejected 並驗證可還原
    let (code, r) = st
        .post("/api/gallery/clean", json!({"scope": "rejected", "dry_run": false}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["dry_run"], json!(false));
    assert_eq!(r["count"], json!(1));
    assert_eq!(r["moved_ids"], json!([unfav_rej]));
    assert_eq!(r["failed"], json!([]));
    assert_eq!(st.app.db.image(unfav_rej).unwrap().unwrap()["deleted"], json!(1));
    assert_eq!(st.app.db.image(fav_old).unwrap().unwrap()["deleted"], json!(0));

    let (code, _) = st
        .post("/api/images/batch", json!({"action": "restore", "ids": r["moved_ids"]}))
        .await;
    assert_eq!(code, 200);
    assert_eq!(st.app.db.image(unfav_rej).unwrap().unwrap()["deleted"], json!(0));

    // 實跑 all_unfav：fav_old 絕對不動
    let (code, r) = st
        .post("/api/gallery/clean", json!({"scope": "all_unfav", "dry_run": false}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["count"], json!(3));
    assert_eq!(r["failed"], json!([]));
    assert!(fav_file.is_file(), "收藏圖絕不可被清倉動到");
    assert_eq!(st.app.db.image(fav_old).unwrap().unwrap()["deleted"], json!(0));
}

#[tokio::test]
async fn unclassified_filter_and_facets() {
    let st = TestStation::start().await;
    let (u1, _) = st.seed_image("u1.png", false, 0, json!({}));
    let (u2, _) = st.seed_image("u2.png", true, 0, json!({}));
    let (in_alb, _) = st.seed_image("in_alb.png", false, 0, json!({}));

    let (code, _) = st
        .post("/api/albums", json!({"name": "分類相簿", "ids": [in_alb]}))
        .await;
    assert_eq!(code, 200);

    let (code, v) = st.get("/api/gallery?unclassified=1").await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["total"], json!(2));
    let mut ids: Vec<i64> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, vec![u1, u2]);

    let (code, facets) = st.get("/api/gallery/facets").await;
    assert_eq!(code, 200, "{facets}");
    assert_eq!(facets["alive"], json!(3));
    assert_eq!(facets["unclassified"], json!(2));
}

#[test]
fn perf_10k_images_fts5_and_model_filter() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("perf_10k.db");
    let db = Db::open(&db_path).unwrap();

    db.with_conn(|c| -> rusqlite::Result<()> {
        let tx = c.unchecked_transaction()?;
        let mut st = tx.prepare(
            "INSERT INTO images(filename, subfolder, type, mode, prompt, negative, seed, width, height, params, created, fav, deleted, model_name, family_name) \
             VALUES(?, 'AnimaWeb', 'output', 'txt2img', ?, 'blurry', ?, 832, 1216, ?, ?, 0, 0, ?, 'anima')",
        )?;
        for i in 0..10_000_i64 {
            let rare = i % 2000 == 0;
            let fname = format!("p_{i:05}.png");
            let prompt = if rare {
                format!("starlight_beacon_xyz sunset anime scene {i}")
            } else {
                format!("generic anime landscape clouds sky portrait {i}")
            };
            let model = if rare {
                "rare-model-v9.safetensors"
            } else {
                "anima-common-v1.safetensors"
            };
            let params = format!("{{\"model\":\"{model}\",\"family\":\"anima\"}}");
            st.execute(rusqlite::params![fname, prompt, i, params, 1_700_000_000.0 + i as f64, model])?;
        }
        drop(st);
        tx.commit()
    })
    .unwrap();

    let t0 = Instant::now();
    let (total_fts, rows_fts) = db
        .gallery(&GalleryQuery {
            q: Some("starlight_beacon".into()),
            limit: 60,
            ..Default::default()
        })
        .unwrap();
    let fts_ms = t0.elapsed().as_millis();
    assert_eq!(total_fts, 5);
    assert_eq!(rows_fts.len(), 5);
    assert!(fts_ms < 500, "FTS5 10k 搜尋耗時過長：{fts_ms}ms");

    let t1 = Instant::now();
    let (total_model, rows_model) = db
        .gallery(&GalleryQuery {
            model: Some("rare-model-v9.safetensors".into()),
            limit: 60,
            ..Default::default()
        })
        .unwrap();
    let model_ms = t1.elapsed().as_millis();
    assert_eq!(total_model, 5);
    assert_eq!(rows_model.len(), 5);
    assert!(model_ms < 500, "model_name 索引 10k 篩選耗時過長：{model_ms}ms");
}
