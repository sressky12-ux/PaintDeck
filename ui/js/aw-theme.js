(()=>{
 const html=document.documentElement,m=matchMedia('(prefers-color-scheme: dark)');
 function apply(){const dark=(html.dataset.theme||'auto')==='dark'||(!['light','dark'].includes(html.dataset.theme)&&m.matches);html.dataset.aw=dark?'graphite':'silver'}
 new MutationObserver(apply).observe(html,{attributes:true,attributeFilter:['data-theme']});m.addEventListener('change',apply);apply()
})();
