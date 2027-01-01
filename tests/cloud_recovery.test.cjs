const test=require("node:test");
const assert=require("node:assert/strict");
const helper=import("../ui/js/cloud-recovery.js");
test("付費機器：成功或未授權不解除本機追蹤",async()=>{
 const {stopTracked}=await helper,ask=()=>assert.fail("wrong prompt");
 assert.deepEqual(await stopTracked(async()=>({ok:true}),"/control","pod1",ask),{ok:true});
 await assert.rejects(stopTracked(async()=>{throw Error("RunPod 回應 403：權限")},"/control","pod1",ask),/403/);
});
test("404 須經控制台核對編號，取消與輸入錯誤時都保留",async()=>{
 const {stopTracked}=await helper;
 const seen=[];
 const api=async(url,{json})=>{
  seen.push(url);
  if(url.endsWith("/stop"))throw Error("無法關機：RunPod 回應 404：權限或已刪除");
  assert.deepEqual(json,{pod:"pod1",confirmed_removed:true});return {ok:true};
 };
 await assert.rejects(stopTracked(api,"/control","pod1",()=>null),/404/);
 await assert.rejects(stopTracked(api,"/control","pod1",()=>"pod2"),/編號不符/);
 assert.deepEqual(seen,["/control/stop","/control/stop"]);
 assert.equal((await stopTracked(api,"/control","pod1",()=>"pod1")).ok,true);
 assert.deepEqual(seen.slice(2),["/control/stop","/control/ack-removed"]);
});
