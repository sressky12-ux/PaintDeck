// Only the operator can confirm a deletion performed on the provider's site.
// Never treat a 404 (which can also mean access has changed) as a receipt.
export async function stopTracked(api,root,pod,ask=message=>window.prompt(message)) {
  try { return await api(root+"/stop",{json:{}}); }
  catch(e) {
    if(!pod||!String(e.message).includes("RunPod 回應 404："))throw e;
    const id=ask("RunPod 查不到機器 "+pod+"，也可能是權限變更。\n請先到 RunPod 控制台確認這台機器已刪除，再輸入機器編號以解除本機紀錄。\n這個動作不能停止計費。不確定請取消。");
    if(id===null)throw e;
    if(id.trim()!==pod)throw Error("機器編號不符。保留本機紀錄，請到 RunPod 控制台確認。");
    return api(root+"/ack-removed",{json:{pod,confirmed_removed:true}});
  }
}
