export const modes = {
  T2VA: "純文字", I2VA: "首幀", FL2VA: "首尾幀", L2VA: "尾幀", Ref2VA: "全參考"
};

// 和 h3.rs::frames 的 17n+5 對齊。Tela 已選好格數，動作接續則已扣掉前導格。
export function guideFrames(shot) {
  if (shot.setup?.engine === "tela" || shot.motion) return shot.length;
  return 5 + Math.ceil((shot.length - 5) / 17) * 17;
}

export function modelText(example, seconds) {
  if (!Number.isFinite(seconds) || seconds <= 0 || seconds >= 60) throw Error("請確認鏡頭長度");
  const end = seconds.toFixed(2);
  const alignment = {
    I2VA: "For the target video, at 0.00 seconds into the target video, <Picture 1> (from [Shot 1]) is fully referenced.",
    FL2VA: "How the reference pictures align with the target video — Picture 1 (from Shot 1) aligns with the 0.00-second mark of the target video; Picture 2 (from Shot 1) aligns with the " + end + "-second mark of the target video.",
    L2VA: "How the reference pictures align with the target video — <Picture 1> (from [Shot 1]) aligns with the " + end + "-second mark of the target video."
  };
  const cut = "00:" + (seconds / 2).toFixed(3).padStart(6, "0");
  const visual = example.visual.replace("{cut}", cut);
  return [
    alignment[example.mode],
    example.definitions && "subject_definitions:\n" + example.definitions,
    example.summary && "summary:\n[reference generation] " + example.summary,
    example.retention && "retention_analysis:\n" + example.retention,
    example.mode === "Ref2VA" ? "detailed_description:\n" + visual : "integrated_multimodal_description: " + visual,
    "overall_soundscape: " + example.sound,
    "non_diegetic_music: " + (example.music || "N/A")
  ].filter(Boolean).join("\n\n");
}

export const examples = [
  {
    title: "打烊前的黃傘", mode: "T2VA",
    lead: "無對白的懸念戲。用一個固定機位，讓觀眾從手勢讀出店員改變了主意。",
    setup: "空白待拍鏡頭，無圖。先讀第一章的三格分鏡，試著指出門外的人從哪裡來。",
    reasoning: "近景鎖鈕和遠處的倒影共用一片玻璃。鎖鈕轉到一半時停住，先讓人聽到腳步，再讓黃傘進入玻璃，最後才換手指施力。片尾那聲鈴響來自門真的移動，和手部動作形成因果。",
    revision: "傘跑進店裡時，先去掉傘主人的細節，只保留外側玻璃上的黃色倒影。要改成店員拒絕等人，保留前半段，讓鎖鈕繼續轉到底、門縫消失，並把門鈴換成門閂扣上的響聲。",
    visual: `[Shot 1] Cinematic live action in a neighborhood bakery at closing time. A static close shot looks diagonally across the inside of a glass door. The brass thumb turn fills the lower left corner. Through a narrow gap at the right edge of the door, a strip of cold street light falls across the dark wooden frame. Warm reflections of the empty bread racks remain faint in the glass. A cuff dusted with flour enters from the left. The baker pinches the thumb turn and starts turning it clockwise. Two quick splashes come from the pavement outside. His fingers stop halfway through the turn. The reflection of a yellow umbrella slides in from the right across the upper pane, grows wider and stops just above his knuckles. His thumb lifts, settles against the opposite edge of the brass and turns it back with a light metallic click. He pulls the door inward a hand's width. The strip of light widens across his hand, the reflection slips toward the edge of the pane and a small bell above the door rings once. Hold on the open gap as the bell decays.`,
    sound: "Fine rain hisses against glass over the low hum of a refrigerator. Two wet footfalls rise above it, followed by a close brass click, a hinge creak and a single clear bell."
  },
  {
    title: "末班車的回答", mode: "T2VA",
    lead: "雙人對話與一次反打。上一鏡的聲源在下一鏡現身，兩人的視線要接得起來。",
    setup: "無圖。第一鏡站務員在左、面向右，第二鏡旅客在右、面向左。切點落在目前鏡長的一半，長台詞先試唸。",
    reasoning: "先在第一鏡邊緣露出旅客的紅圍巾，把反打和同一個空間綁在一起。第一句結束才切，讓回話另起一鏡。背景列車始終往同一方向走，聽得見的煞車聲也跨過切點。",
    revision: "若兩人搶著說同一句，先把未發言者留在畫外，只讓紅圍巾入鏡。換語言時連同方括號裡的語言標籤一起換，保留編號與視線。",
    visual: `[Shot 1] Live-action night photography, muted blue shadows and warm fluorescent light. In a medium close-up on a covered station platform, a station attendant in a navy cap occupies the left third, looking screen right. A soft strip of red scarf marks the passenger's shoulder at the right edge. Behind them the lit windows of a train glide steadily from left to right. The attendant raises his ticket punch but pauses before closing it. The attendant, a man with a low grainy voice (S1), looks up and asks briskly in Mandarin, <d>[Chinese] 你還上車嗎？</d> His mouth closes. The brakes begin to squeal behind him.

[Shot 2] At {cut}, the camera cuts to a reverse close-up from the same side of the platform axis. The woman in the red scarf fills the right third, facing screen left. The squeal carries across the cut. She glances down at her unpunched ticket and folds it once. The passenger, a woman with a clear, soft midrange voice (S2), answers in a measured Mandarin voice, <d>[Chinese] 我等下一班。</d> She meets his gaze again as the last lit window passes to the right and the platform behind her goes dark.`,
    sound: "A low rolling rumble underlies the exchange. The thin whine of the brakes crosses the cut, with a dry paper crease close to the microphone before the wheels recede."
  },
  {
    title: "陶杯後的鑰匙", mode: "T2VA",
    lead: "商品微距與橫移。鏡頭換位置，靜物留在原地，最後用焦點揭露一個線索。",
    setup: "無圖。讓杯子在前，鑰匙在後，斜射光從左邊照進來。這例只寫場外配樂，沒有角色聽得見的音樂。",
    reasoning: "相機右移時，前景杯身相對後景向左滑。等到杯緣完全離開鑰匙再移焦，觀眾會先發現亮點，再看清齒紋。固定桌面刮痕可以用來判斷道具有沒有自己滑動。",
    revision: "若鑰匙憑空出現，讓開頭露出一小段鑰匙環。若反光太強，把直射光換成薄窗簾濾過的光。換成珠寶時一併更換齒紋和磨損位置。",
    visual: `[Shot 1] A live-action tabletop macro study in soft morning light. The camera sits almost level with an oak counter. A blue ceramic cup fills the center foreground, its chipped foot resting exactly where two scratches cross in the wood. A tiny brass crescent peeks out to the right of its base. The window on the left casts a long pale rectangle across the back of the counter. The camera trucks right at slow speed, parallel to the front edge of the counter. The near rim passes left across the frame faster than the distant window reflection. The brass crescent opens into the round bow of an old key lying flat a palm's width behind the cup. The camera eases to a stop as the last tooth clears the silhouette of the cup. Both objects stay planted on the wood. Focus shifts from the chipped blue glaze to the shallow file marks along the brass teeth. A passing cloud softens the reflection along the shaft. Hold the sharp key in the right half of the composition while the cup forms a soft blue border on the left.`,
    sound: "A wall clock ticks evenly in a quiet room. A light gust brushes leaves against the outer window, then fades.",
    music: "Two widely spaced felt-piano notes enter as the brass ring clears the cup. A low bowed string sustains under the second note and fades before the end."
  },
  {
    title: "窗邊回頭的人", mode: "I2VA",
    lead: "真人肖像微動。視線先走，頭部跟上，最後才輪到髮尾與衣領。",
    setup: "首幀放一張靠火車窗坐著的側面半身照，窗在畫面左側，人物穿深色外套。若用自己的照片，先改髮型、耳飾與窗戶方向。",
    reasoning: "起始句先鎖住原有構圖。畫外響聲提供轉頭理由，眼神和下巴分次到位，耳環再晚一拍停住。用窗框固定背景，可將臉部變化和攝影機晃動分開看。",
    revision: "臉在轉動中走樣時，先把終點縮到四分之三側臉，保留遠側鼻樑輪廓。若原圖沒有耳環，刪掉耳環的擺動，讓鬢髮承擔同一個收尾節拍。",
    visual: `[Shot 1] Live-action portrait photography. The opening matches <Picture 1>, a chest-up view of a woman in a dark coat seated on the right side of a train window. Her short black hair is tucked behind her near ear, a single silver drop earring visible against her neck. She looks out toward the left. Cool daylight traces the bridge of her nose. The vertical rubber window seal stays near the left edge throughout the shot. A soft double tap sounds from the aisle on the camera side. Her eyes leave the glass first. She blinks once, then turns her chin slowly toward the aisle until the far eye becomes visible in a three-quarter view. Her shoulders stay against the seat. The collar compresses slightly where her jaw passes over it. The earring swings past its resting point and settles while a loose strand of hair slides forward against her cheek. She takes in a short breath and lets the corners of her mouth lift. The camera remains still as her gaze holds just to the right of the lens.`,
    sound: "A muted wheel rhythm and faint window vibration run beneath two dry taps. Cloth brushes the seat and a close breath is audible as the turn ends."
  },
  {
    title: "紙船過橋", mode: "I2VA",
    lead: "二維水彩動畫。用水流推進主體，在橋墩遮住它時，讓觀眾仍能推斷船的位置。",
    setup: "首幀用水彩河道圖，左下有紅紙船，右邊是石橋洞與近岸橋墩。船頭朝右，水面有零星浮葉。",
    reasoning: "船、浮葉和倒影構成三條運動線。浮葉先進陰影，船隨後經過橋墩，波紋留在後面。水平搖鏡只轉向、保持高度，紙張紋理與墨線粗細也要維持。",
    revision: "船在遮擋後變成兩艘，先讓石墩只遮住船頭，保留紅色船尾可見。想改成夜景時，首幀也要換成夜色，避免零秒就要求換光。",
    visual: `[Shot 1] Hand-painted 2D watercolor animation on textured cream paper. The opening composition follows <Picture 1>. A small vermilion paper boat points right in the lower left of a shallow green canal. Its high triangular fold has a thin white crease. A stone arch and the narrow near pier frame the right side. A single ocher leaf drifts just ahead of the bow. The leaf turns slowly as it enters the cool shadow of the bridge. The same current lifts the bow, lets it settle, then carries the boat after the leaf. The camera pans right gently from a fixed height, keeping the waterline level. The near pier briefly hides the tip of the bow while the red stern remains visible on its left. The bow emerges on the right, followed by the white crease and the stern in that order. A soft splash echoes under the arch. The pan slows as the boat glides into the next patch of sunlight. Two thin ripples spread behind it, breaking the reflected arch into uneven green strokes. Fine paper grain stays visible through the translucent washes.`,
    sound: "A narrow stream murmurs against stone. A soft lap gains a short hollow echo underneath the arch, then opens out into quiet running water.",
    music: "A wooden flute plays a short rising phrase over two quiet plucked strings, leaving the last ripple unaccompanied."
  },
  {
    title: "唱針落下之前", mode: "FL2VA",
    lead: "首尾構圖一致的機械運動。讓唱臂沿固定轉軸移動，再把針尖交給唱片。",
    setup: "首幀是黑膠唱片已在旋轉、唱臂懸在右側的斜俯視圖。尾幀換成同一台唱盤、針尖已接觸外圈。兩張的轉軸、唱片中心與桌緣應對齊。",
    reasoning: "唱臂先水平畫弧，到達外圈上方後才下降。接觸一刻決定底噪何時出現。音箱播放的是場景內的音樂，所以琴聲寫在主描述，配樂欄保持 N/A。",
    revision: "唱臂變長時，用底座螺絲當固定點，對照兩張圖的唱臂長度。若唱針到最後才跳下去，將接觸提前，剩餘時間只保留唱片旋轉與唱針細震。",
    visual: `[Shot 1] Cinematic live-action detail in a single uninterrupted high three-quarter shot. The opening frame matches Picture 1. A black record rotates clockwise on a walnut turntable. The silver tonearm is raised on the right, its round pivot fixed beside a small brass screw in the upper right corner. The center spindle and the front edge of the cabinet stay fixed in the frame. The raised arm swings inward in a shallow horizontal arc about its pivot, maintaining the distance between the hinge and the black cartridge. The cartridge slows directly above the outer lead-in groove. A quiet click comes from the cueing mechanism. The arm lowers gradually, narrowing the gap between the stylus and its reflection in the vinyl. As they meet, a soft burst of surface crackle comes from a speaker off to the left. A muted guitar chord follows from that speaker. The arm settles with a tiny vibration while a narrow band of light continues to travel across the turning grooves. The final composition holds the cartridge at the outer edge in the exact position shown in Picture 2.`,
    sound: "A faint motor hum runs throughout. A small mechanical click precedes the dry surface crackle, which settles to a low steady hiss."
  },
  {
    title: "空椅上的草帽", mode: "L2VA",
    lead: "從結局倒推開場。先放好所有不需要動的元素，讓缺少的那件物品最後抵達。",
    setup: "只放尾幀。照片裡有靠窗木椅，草帽擱在椅面，黑緞帶尾端垂過前緣，畫面沒有人。",
    reasoning: "開頭留下空椅與相同日照。帽子在手上、帽沿接觸、手指鬆開、手離開畫框，最後只剩緞帶繼續動。若把帽子在第一句就寫成椅上的靜物，會失去進場的空間。",
    revision: "手留到片尾時，先讓手退出再寫緞帶落定。若改用有人的尾圖，最後一個動作要改成人物停在指定姿勢，並重新核對手和物件誰遮住誰。",
    visual: `[Shot 1] A locked-off live-action medium shot in a sunlit hallway. An empty wooden chair stands against a pale green wall, its seat angled slightly toward the camera. A diagonal patch of window light crosses the front slat. Dust floats above the bare seat. From the upper right a hand carries a straw hat into view, holding it by the crown. Its oval shadow sweeps down the wall and shrinks onto the seat as the hand lowers it. The far brim touches the rear slat first. The hand tips the crown gently forward until the near brim rests on the front edge. The woven straw makes a short dry scrape. The fingers open and lift clear of the crown. The hand withdraws completely through the upper right edge. A loose end of the black ribbon slides over the front of the chair and swings once before coming to rest. The camera holds on the still life, matching the hat angle, ribbon placement, chair silhouette and strip of sunlight in <Picture 1> at the end.`,
    sound: "Distant cicadas carry through an open window. A sleeve rustles, woven straw grazes wood and the ribbon brushes the front slat before the hallway returns to stillness."
  },
  {
    title: "山城郵差", mode: "Ref2VA",
    lead: "把人物搬到另一張場景圖裡。分開描述身分與地點，讓新動作有空間發生。",
    setup: "僅啟用兩張不同的圖。人物圖一是短髮郵差，穿芥黃色外套，斜背皮包。場景圖二是濕石階與藍門，門在右上。首尾幀留空。依自己的兩張圖改定義和細節。",
    reasoning: "Subject 1 永遠指人物，Subject 2 永遠指山城街景。保留人物外觀與背帶方向，放開原姿勢和原背景。場景保留門的位置、石階坡度與光源。把跨步、包帶受力、手碰到門的順序寫回詳細描述，不能只在摘要說「去送信」。",
    revision: "若把場景圖裡的路人也帶進來，先裁掉路人或縮小場景定義。若人物左右翻轉，逐段核對皮包在哪側、哪隻手敲門。更換圖片時，先改定義，再改保留分析和動作，最後核對拍攝單的圖號。",
    definitions: `<Subject 1> is the postal worker from <Picture 1>, with a short black bob, a mustard raincoat and a brown satchel hanging at her left hip from a strap over her right shoulder.
<Subject 2> is the hillside lane from <Picture 2>, with wet stone steps climbing to a blue door at the upper right, a low white wall on the left and a warm lamp above the door.`,
    summary: "The target video follows <Subject 1> up the last steps of <Subject 2>. She reaches the blue door, steadies her satchel and knocks twice.",
    retention: `<Subject 1> (appears in [Shot 1]): partially_preserved - retain her facial features, bob, coat color and satchel orientation. Replace the original standing pose with a climb and leave the portrait background behind.
<Subject 2> (appears in [Shot 1]): fully_preserved - preserve the slope, wall, position of the blue door, damp surface and warm light above the entrance.`,
    visual: `Naturalistic live-action photography with cool overcast daylight and a narrow pool of amber lamplight. Wet stone produces soft broken reflections.
[Shot 1] A medium-wide view looks uphill from the left side of the steps in <Subject 2>. The blue door occupies the upper right. <Subject 1> climbs from the lower left toward it, seen in three-quarter profile. Her leading boot lands flat on the last wet step with a compact slap. The camera tracks alongside her at walking speed, rising slightly with the slope and keeping the doorway ahead of her. The satchel swings forward against her left thigh as she stops. She catches it with her left palm. The camera settles at shoulder height. Lamplight picks out beads of water along the shoulder seam of the mustard coat. She raises her right hand, taps the blue wood twice with her knuckles, then holds her hand just clear of the paint. Her chin tips toward the door as she listens. The strap remains taut from her right shoulder to the bag at her left hip.`,
    sound: "Runoff trickles along the stone wall. Wet boot soles, a short leather creak and two distinct hollow knocks stand out in the quiet lane."
  }
];
