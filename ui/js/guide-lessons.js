// Each lesson follows a real control. No generation, downloads or asset writes here.
export function courses(t) {
  return [
    ["Ⅲ","gen",t("人像構圖","Framing"),[
      ["frame","#sizeInputs",t("先決定她佔多少畫面","Frame the portrait"),
       t("點中間的交換鍵，觀察直幅與橫幅的差別。直幅適合站姿，橫幅能多留一些海岸。再按一次就能換回來。","Swap width and height. Portrait suits a standing figure, landscape leaves space for the shore. Swap again to restore.")],
      ["crop","#prompt",t("拉近或退後","Change the shot"),
       t("半身用 upper body。想畫全身，把它換成 full body，加上 barefoot, standing on sand，讓腳下也有景物。","Use upper body for a close shot. For full body, add barefoot, standing on sand to describe what belongs at her feet.")],
      ["light","#prompt",t("替髮梢留一道光","Light the hair"),
       t("保留人物和構圖，只把 moonlight 換成 sunset。保留 soft rim light，讓她的輪廓從海面分離。","Keep the subject and framing. Replace moonlight with sunset and keep soft rim light to separate her from the sea.")]
    ]],
    ["Ⅳ","gen",t("改圖與重繪","Retouch"),[
      ["edit",'#modeSeg [data-mode="img2img"]',t("借一張舊作","Start from an image"),
       t("點「圖生圖／改圖」。用一張已經喜歡的人像練習換背景，先別急著按生成。","Choose Image to Image. Start with a portrait whose background you want to change. Hold off on generating.")],
      ["source","#refFromGallery",t("挑一張參考圖","Choose a reference"),
       t("從圖庫選一張主圖。先只放一張，檢查預覽裡的臉和構圖。多張參考需要支援的模型。","Pick one image from the gallery. Check the face and framing before adding anything else. Multiple inputs require a compatible model.")],
      ["strength","#denoise",t("留下多少原圖","How much to redraw"),
       t("小幅修飾可從 0.30 試起。數值越高，姿勢和五官也越容易變。固定種子，一次只改 0.10，比較差別。","For small changes try 0.30. Higher values can shift the face and pose. Hold the seed constant and compare in steps of 0.10.")],
      ["patch",'#modeSeg [data-mode="inpaint"]',t("只改一小塊","Edit one area"),
       t("若只想換耳環，切到局部重繪，選好原圖再點「畫遮罩」。把舊耳環和周圍一小圈塗進去，避開眼睛。","For a new earring, choose Inpaint, select the source and paint a mask over the old earring with a little margin. Avoid the eyes.")],
      ["mask","#maskEdit",t("檢查遮罩邊緣","Inspect the mask"),
       t("放大看耳朵和髮絲的交界。遮罩畫太寬會連頭髮一起改。確認遮罩後，提示詞寫想要的新耳環，例如 pearl earrings。","Check the hairline at the ear. A wide mask changes the hair too. Confirm the mask and describe the new earrings, e.g. pearl earrings.")]
    ]],
    ["Ⅴ","loras",t("挑選 LoRA","LoRA library"),[
      ["family","#loraFamily",t("先對底模家族","Match the base"),
       t("打開家族選單，選跟底模相同的家族。Anima 和 SDXL 的卡不能隨意混搭。","Filter by your base model’s family. Anima and SDXL cards aren’t interchangeable.")],
      ["findLora","#loraQ",t("從一張卡開始","Find a single card"),
       t("輸入一段卡名，點開候選卡看範例與觸發詞。找不到時，先清空搜尋，再檢查家族篩選。","Search part of the name. Open a match to check samples and trigger words. Clear the query and check the family if nothing matches.")],
      ["favorite","#loraFav",t("收好常用畫風","Keep favorites close"),
       t("勾選「只看收藏」試試，再取消就能看回全部。回生成頁插入一張卡，用同一個種子比較權重，別一次疊太多張。","Toggle favorites on and off. In Generate, try one compatible card and compare strengths using the same seed.")]
    ]],
    ["Ⅵ","assets",t("角色資產","Character cards"),[
      ["chars","#asQ",t("找到熟悉的角色","Find a character"),
       t("試著輸入角色名字或髮色。點一張卡就能看設定。若還沒有卡片，可按「新增」建立角色。","Search a name or hair color, then open a card. If the library is empty, start a new character.")],
      ["identity","#asLookZh",t("留下不會變的特徵","Keep the constants"),
       t("角色外觀記長銀髮、金眸、右眼黑色眼罩。今天的海灘和穿搭留給提示詞，明天換場景就不必改卡。","Record silver hair, golden eyes and a black patch over her right eye. Keep the beach and clothing in the prompt so they can change.")],
      ["references","#asImgGal",t("配一張清楚的臉","Choose a clear face"),
       t("從圖庫挑一張臉部清楚的圖，標好用途。全身造型可以另放一張。只有確定要保留修改時才按儲存。","Choose a clear portrait and label its role. Add a separate full outfit reference if needed. Save only changes you intend to keep.")]
    ]],
    ["Ⅶ","gallery",t("找回作品","Gallery"),[
      ["search","#galQ",t("用畫面找回記憶","Find a past scene"),
       t("試著搜尋 moonlight 或以前用過的種子。關鍵字要和當時的提示詞相符，清空搜尋就能看回其他作品。","Try moonlight or a previous seed. Match the original prompt, then clear the query to see other works.")],
      ["filters","#galFiltToggle",t("縮小範圍","Narrow the results"),
       t("打開「篩選」，用日期或底模縮小範圍。結果太少時，看看搜尋框裡是否還有文字。","Open Filters and narrow by date or model. Check for leftover search text if results seem sparse.")],
      ["sort","#galSort",t("找出最喜歡的一張","Surface your favorites"),
       t("把排序換成「收藏的排前面」，再點開一張作品查看。結束後，想按時間瀏覽就切回「新到舊」。","Sort favorites first and inspect an image. Switch back to newest first for chronological browsing.")]
    ]]
  ];
}
