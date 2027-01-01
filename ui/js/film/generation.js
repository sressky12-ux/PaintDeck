const $ = id => document.getElementById(id);

// Borrow the editor's actual fields. Keep handlers, undo and one source of truth for both desks.
export function generationDesk(stop, shot) {
  let wanted = true, active = false, wasOpen, opening = false;
  const homes = new Map();
  const originalSeedHint = $("fixedSeed").placeholder;
  // Small line icons keep the rail readable even at compact sizes.
  const paths = {
    genInput:"M4 20l5-1L21 7l-4-4L5 15z M14 6l4 4 M14 20h7",
    genFrames:"M8 4H3v16h5 M16 4h5v16h-5 M8 12h8m-3-3 3 3-3 3",
    library:"M3 6h7l2 2h9v12H3z M5 3h6l2 2h6",
    layout:"M3 4h18v16H3z M3 9h18 M9 9v11 M15 9v11",
    preview:"M3 5h18v14H3z M10 9l5 3-5 3z",
    genSettings:"M3 7h4m4 0h10M3 17h10m4 0h4M7 5h4v4H7zM13 15h4v4h-4z",
    loraBox:"M12 3l10 5-10 5L2 8z M2 12l10 5 10-5 M2 16l10 5 10-5",
    genMore:"M5 3v9m0 4v5M3 12h4v4H3zM12 3v3m0 4v11M10 6h4v4h-4zM19 3v11m0 4v3M17 14h4v4h-4z",
    openLab:"M12 2l9 5v10l-9 5-9-5V7z M3 7l9 5 9-5 M12 12v10",
  };
  for (const b of $("genNav").querySelectorAll("button")) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg","svg");
    const path = document.createElementNS(svg.namespaceURI,"path");
    svg.setAttribute("viewBox","0 0 24 24");
    svg.setAttribute("aria-hidden","true");
    path.setAttribute("d",paths[b.dataset.go || b.dataset.tool]);
    svg.append(path);
    b.prepend(svg);
  }
  function move(target, ...elements) {
    for (const el of elements) {
      const slot = document.createComment("director");
      el.before(slot);
      homes.set(el, slot);
      $(target).append(el);
    }
  }
  function enter() {
    wasOpen = $("recipe").open;
    $("recipe").open = true;
    move("genBar", $("undo"), $("redo"));
    move("genMedia", $("h3Board"));
    move("genRoles", $("refSlots"), $("tmActor"));
    move("genLink", $("link").labels[0], $("link"));
    move("genFrames", $("frames"), $("motionNote"), $("motionSizeLabel"));
    move("genEngine", $("engine"));
    move("genLength", $("seconds").labels[0], $("seconds"));
    move("genSteps", $("sampleSteps").parentElement);
    move("genSeed", $("fixedSeed").labels[0], $("fixedSeed"));
    $("fixedSeed").placeholder = "隨機";
    move("genSpecs", $("recipeLabel"));
    move("genOptions", $("loraBox"));
    move("genSettings", $("recipe"));
    move("genMore", $("continuity"), $("filmCheck").parentElement);
    move("genInput", $("warn"), $("draftActions"), $("telaPreview"));
    // Keep the job status in view when parameters are scrolled.
    move("genInfo", $("telaProgress"));
    page("genSettings");
  }
  function leave() {
    $("loraBox").hidden = false;
    $("fixedSeed").placeholder = originalSeedHint;
    for (const [el, slot] of homes) slot.replaceWith(el);
    homes.clear();
    $("recipe").open = wasOpen;
  }
  const preview = () => $("direct").click();
  $("generateView").onclick = () => {
    stop();
    wanted = true;
    opening = true;
    try { $("direct").click(); } finally { opening = false; }
  };
  $("direct").addEventListener("click", () => {
    if (!opening) wanted = false;
    stop();
  }, true);
  $("genPreview").onclick = preview;
  $("genNext").onclick = () => $("add").click();
  $("poseOpen").addEventListener("click", () => { if (active) preview(); }, true);
  const links = [...$("genNav").querySelectorAll("[data-go]")];
  function mark(button) {
    for (const link of links) link.setAttribute("aria-current", link === button ? "location" : "false");
  }
  const tabs = [...$("genTabs").children];
  function page(id) {
    for (const tab of tabs) {
      const selected = tab.dataset.page === id;
      tab.setAttribute("aria-pressed", String(selected));
      $(tab.dataset.page).hidden = !selected;
    }
    $("genOptions").scrollTop = 0;
  }
  for (const tab of tabs) tab.onclick = () => {
    page(tab.dataset.page);
    mark(links.find(link => link.dataset.go === tab.dataset.page));
  };
  for (const button of links) button.onclick = () => {
    const id = button.dataset.go;
    if (tabs.some(t => t.dataset.page === id)) page(id);
    const el = $(id);
    el.scrollIntoView({block:"start"});
    mark(button);
  };
  for (const button of $("genNav").querySelectorAll("[data-tool]")) button.onclick = () => {
    const key = button.dataset.tool;
    if (key === "preview" || key === "layout") preview();
    if (key !== "preview") $(key).click();
  };
  return mode => {
    const on = wanted && mode === "direct";
    if (active !== on) {
      active = on;
      document.body.classList.toggle("generating", on);
      $("genDesk").hidden = !on;
      if (on) { enter(); mark(links[0]); }
      else leave();
    }
    $("generateView").classList.toggle("on", on);
    $("generateView").setAttribute("aria-pressed", String(on));
    if (on) {
      const tela = $("engine").value === "tela";
      $("genShot").textContent = $("shot").textContent;
      $("genTime").textContent = (shot().length / 24).toFixed(2) + " s   /   " + shot().length + " f   /   24 fps";
      $("genHint").textContent = shot().asset ? "此鏡已有成片，按「接著拍」新增一鏡" :
        tela ? "可混用圖片、影片與音訊，按 ＠ 引用素材" :
        shot().h3Board?.off ? "素材板已停用，展開素材板即可重新啟用" :
        "可拖入素材，按 ＠ 插入編號 · 不加素材即可文生影片";
      $("genLanes").hidden = tela;
      $("genRoleCount").textContent = $("refCount").textContent;
      if (links[0].dataset.engine !== $("engine").value) {
        $("genRoles").open = tela;
        links[0].dataset.engine = $("engine").value;
      }

      $("genPreview").textContent = shot().asset ? "查看成片" : "預覽與版本";
      $("genNext").title = shot().asset ? "目前已有成片，新增待拍鏡頭" : "新增待拍鏡頭";
    }
    return on;
  };
}
