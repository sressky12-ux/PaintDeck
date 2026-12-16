// 只用畫面差異判斷疑似停格。是否刻意靜止仍由剪輯者決定。
export function tailCheck(changes) {
  if (changes.length < 5 || changes.some((x) => !Number.isFinite(x))) throw Error("缺少片尾分析資料");
  const tail = changes.slice(-5);
  return { still: tail.every((x) => x < 0.8), mean: tail.reduce((a, b) => a + b, 0) / 5 };
}
export async function retakes({ limit, request, signal, submit, receive, measure, keep }) {
  if (![1, 2, 3].includes(limit)) throw Error("重拍上限須為 1～3 次");
  const results = [];
  for (let pass = 0; pass <= limit; pass++) {
    signal.throwIfAborted();
    const next = pass ? { ...request, ticket: crypto.randomUUID(), seed: (request.seed + pass) % 2147483648 } : request;
    await submit(next, pass);
    signal.throwIfAborted();
    const file = await receive(next);
    signal.throwIfAborted();
    const report = tailCheck(await measure(file));
    signal.throwIfAborted();
    await keep(next, file, report);
    results.push(report);
    if (!report.still) break;
  }
  return results;
}
