//! 背景工作登記（漫畫台、導演台、整本上色共用；H3 長片登記在 app.h3，用 OnDrop 除名）。
//! begin：檢查「這個 id 有沒有在跑」和登記在同一次加鎖（兩個視窗同時按開始只有一個成功）；
//! 回傳的 RunGuard 被丟掉時才除名，而且只除自己那一筆（先結束的不會把後來重新開始的登記拿掉）。
//! spawn_guarded：工作不管怎麼結束（含 panic：diagnostics::spawn 接住後會再往外丟）都會丟掉 guard，不會永遠「正在跑」。
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;

type Runs = HashMap<String, (u64, CancellationToken)>;

/// id → (這次登記的序號, 停止用的 token)
#[derive(Clone, Default)]
pub struct RunRegistry(Arc<Mutex<Runs>>);

static GENERATION: AtomicU64 = AtomicU64::new(1);

impl RunRegistry {
    pub fn new() -> RunRegistry {
        RunRegistry::default()
    }

    fn map(&self) -> MutexGuard<'_, Runs> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 登記一個背景工作；同一個 id 已經在跑就回 None
    pub fn begin(&self, id: &str) -> Option<RunGuard> {
        let mut m = self.map();
        if m.contains_key(id) {
            return None;
        }
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        let token = CancellationToken::new();
        m.insert(id.to_string(), (generation, token.clone()));
        Some(RunGuard { reg: self.clone(), id: id.to_string(), generation, token })
    }

    pub fn token(&self, id: &str) -> Option<CancellationToken> {
        self.map().get(id).map(|(_, t)| t.clone())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.map().contains_key(id)
    }

    pub fn is_empty(&self) -> bool {
        self.map().is_empty()
    }

    pub fn ids(&self) -> Vec<String> {
        self.map().keys().cloned().collect()
    }
}

/// 一筆登記；丟掉時除名（只除自己這一筆）
pub struct RunGuard {
    reg: RunRegistry,
    id: String,
    generation: u64,
    token: CancellationToken,
}

impl RunGuard {
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        let mut m = self.reg.map();
        if m.get(&self.id).is_some_and(|(g, _)| *g == self.generation) {
            m.remove(&self.id);
        }
    }
}

/// 丟掉時跑一次 f（登記不在 RunRegistry 的，例如 H3 長片在 app.h3）
pub struct OnDrop<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> OnDrop<F> {
    pub fn new(f: F) -> OnDrop<F> {
        OnDrop(Some(f))
    }
}

impl<F: FnOnce()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// 背景跑 work；結束（含 panic）先丟掉 guard 除名，再把結果交給 finish（送 end／error 通知）
pub fn spawn_guarded<G, T, W, F>(guard: G, work: W, finish: F)
where
    G: Send + 'static,
    T: Send + 'static,
    W: std::future::Future<Output = T> + Send + 'static,
    F: FnOnce(T) + Send + 'static,
{
    crate::diagnostics::spawn(async move {
        let guard = guard;
        let r = work.await;
        drop(guard);
        finish(r);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_is_exclusive_and_drop_unlists() {
        let reg = RunRegistry::new();
        let g = reg.begin("a").unwrap();
        assert!(reg.begin("a").is_none(), "同一個 id 不能同時跑兩個");
        assert!(reg.contains("a") && !reg.is_empty());
        let t = reg.token("a").unwrap();
        t.cancel();
        assert!(g.token().is_cancelled());
        drop(g);
        assert!(!reg.contains("a") && reg.is_empty());
    }

    #[test]
    fn stale_guard_does_not_remove_newer_run() {
        let reg = RunRegistry::new();
        let old = reg.begin("a").unwrap();
        // 模擬舊的登記已經被拿掉、又重新開始一個：舊的 guard 結束時不能把新的除名
        reg.map().remove("a");
        let new = reg.begin("a").unwrap();
        drop(old);
        assert!(reg.contains("a"));
        drop(new);
        assert!(!reg.contains("a"));
    }

    #[test]
    fn concurrent_begin_only_one_wins() {
        let reg = RunRegistry::new();
        let hs: Vec<_> = (0..16).map(|_| {
            let r = reg.clone();
            std::thread::spawn(move || r.begin("book").map(std::mem::forget).is_some())
        }).collect();
        let wins = hs.into_iter().map(|h| h.join().unwrap()).filter(|w| *w).count();
        assert_eq!(wins, 1);
    }

    #[tokio::test]
    async fn panic_in_work_still_unlists() {
        let reg = RunRegistry::new();
        let g = reg.begin("p").unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let reg2 = reg.clone();
        let h = tokio::spawn(async move {
            let _g = g;
            let _tx = tx;
            panic!("模擬背景工作當掉");
        });
        assert!(h.await.is_err());
        let _ = rx.await;
        assert!(!reg2.contains("p"), "panic 後也要除名");
    }
}
