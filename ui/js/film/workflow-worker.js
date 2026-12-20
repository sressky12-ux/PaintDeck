import {inspect,flattened} from "./workflow.js";
onmessage=async({data:{file,save}})=>{
 try{
 const raw=await file.arrayBuffer(),obj=JSON.parse(new TextDecoder("utf8",{fatal:true}).decode(raw));
 const hash=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",raw)),n=>n.toString(16).padStart(2,"0")).join("");
 if(save){
 const graph=flattened(obj);
 if(!graph.nodes){postMessage({graph});return}
 const bytes=new TextEncoder().encode(JSON.stringify(graph));
 let encoded="";
 for(let i=0;i<bytes.length;i+=24576)encoded+=btoa(String.fromCharCode(...bytes.subarray(i,i+24576)));
 postMessage({data_b64:encoded,file_name:"expanded.json"});return;
 }
 postMessage({info:inspect(obj),hash});
 }catch(e){postMessage({error:e.message})}
};
