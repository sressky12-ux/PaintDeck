// Also imported by the local MCP server. Media origins follow the same split as the site build.
(function () {
  const libraries = {
    pose:['姿勢','Pose'], depth:['深度姿勢','Depth pose'], costume:['服裝','Outfit'],
    anime:['動畫服裝','Anime outfit'], portrait:['人像','Portrait'], expr:['表情','Expression'],
    hair:['髮型','Hairstyle'], dyn:['歷代服飾','Historical dress'], scene:['場景','Scene'],
    light:['光影','Lighting'], prop:['道具','Prop'], furn:['家具','Furniture']
  };
  function reference(item, angle = 0, site, language = 'zh', assetHost = site) {
    const view = item.angles?.[angle];
    const image = view || item;
    const display = view ? image.i || image.m : image.m || image.i;
    const path = display || image.o || image.t;
    const url = new URL(path, (display ? site : assetHost).replace(/\/$/,'')+'/').href;
    const en = language === 'en';
    const label = [libraries[item.type][en ? 1 : 0], en ? item.id : item.ti || item.zh || item.id,
      view && (en ? view.en : view.zh)].filter(Boolean).join(' · ');
    return {label,url};
  }
  function formatBrief(prompt, references, language = 'zh') {
    const en = language === 'en';
    const lines = [];
    if (references.length) {
      lines.push(en ? 'Reference images' : '參考圖');
      references.forEach((ref,index) => {
        const slot = (en ? 'Image ' : '圖 ') + (index+1);
        const value = ref ? ref.label+' — '+ref.url : (en ? 'Attach this local image separately.' : '請另附這張本地參考圖。');
        lines.push('- '+slot+' · '+value);
      });
    }
    return [prompt,lines.join('\n')].filter(Boolean).join('\n\n');
  }
  if (typeof module !== 'undefined' && module.exports) {
    module.exports.reference = reference;
    module.exports.formatBrief = formatBrief;
  } else {
    window.PoseWearReferences = {reference,formatBrief};
  }
})();
