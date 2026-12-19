<script setup lang="ts">
import { ref, computed, watch } from "vue";
import { writeText, readText } from "@tauri-apps/plugin-clipboard-manager";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "../composables/useToast";
import { useAccountsStore, type BeanfunAccount, type GameAccount } from "../stores/accounts";
import { sendEmbed, useDiscordShare, EMBED_COLOR_KEY } from "../composables/useDiscord";
import { useHidden } from "../composables/useHidden";
import { useMainAction } from "../composables/useMainAction";
import { contextMenuStyle } from "../composables/contextMenu";
import { useGameResolution } from "../composables/useGameResolution";
import { useSafeMode } from "../composables/useSafeMode";
import ExportProgress from "../components/ExportProgress.vue";

const HUES = [210, 150, 270, 35, 0, 190];
// 右鍵選單裡可以挑的頭像底色：自動分配的那六個再加一個粉紅
const AVATAR_HUES = [...HUES, 320];
const AVATAR_MEMORY_KEY = "kusei:avatar_memory";

// 帳號每次重新加入 id 都是新的，所以跟別名一樣用遊戲帳號組合當 key 記住選過的底色
const avatarMemory = ref<Record<string, number>>(JSON.parse(localStorage.getItem(AVATAR_MEMORY_KEY) ?? "{}"));
const gameSetKey = (acc: BeanfunAccount) => acc.gameAccounts.map(g => g.sid).sort().join("|");

function hue(acc: BeanfunAccount) {
  const picked = avatarMemory.value[gameSetKey(acc)];
  if (picked !== undefined) return picked;
  let h = 0;
  for (let i = 0; i < acc.id.length; i++) h = (h * 31 + acc.id.charCodeAt(i)) & 0xffff;
  return HUES[h % HUES.length];
}

function setAvatarHue(accountId: string, h: number) {
  const acc = store.accounts.find(a => a.id === accountId);
  closeContextMenu();
  if (!acc) return;
  avatarMemory.value = { ...avatarMemory.value, [gameSetKey(acc)]: h };
  localStorage.setItem(AVATAR_MEMORY_KEY, JSON.stringify(avatarMemory.value));
}

defineEmits<{ addAccount: []; reauth: [string] }>();

const store = useAccountsStore();

// 安全模式「忘記全部」會把帳號跟記憶一起清掉；帳號清空時重讀一次，免得舊顏色還留在畫面這邊
watch(() => store.accounts.length === 0, (empty) => {
  if (empty) avatarMemory.value = JSON.parse(localStorage.getItem(AVATAR_MEMORY_KEY) ?? "{}");
});
const expanded = ref<Set<string>>(new Set());

// accountId 是 null＝在帳號以外的地方按的右鍵，選單裡只有「進入安全模式」。
const contextMenu = ref<{ x: number; y: number; accountId: string | null } | null>(null);

const { hasPin, quickLock, lock } = useSafeMode();
const canQuickLock = computed(() => quickLock.value && hasPin.value);

const menuStyle = computed(() => {
  if (!contextMenu.value) return {};
  const { x, y, accountId } = contextMenu.value;
  return accountId !== null ? contextMenuStyle(x, y, 4, 2) : contextMenuStyle(x, y, 1);
});

function openContextMenu(e: MouseEvent, accountId: string) {
  e.stopPropagation();
  contextMenu.value = { x: e.clientX, y: e.clientY, accountId };
}
// 空白處的右鍵（帳號卡片上的不算，卡片自己擋掉了）：沒開快捷就沒有東西可以列，
// 不開一個空的選單出來
function openPageMenu(e: MouseEvent) {
  if (!canQuickLock.value) return;
  contextMenu.value = { x: e.clientX, y: e.clientY, accountId: null };
}
function closeContextMenu() { contextMenu.value = null; }

async function enterSafeMode() {
  closeContextMenu();
  try {
    await lock();
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
  }
}

function deleteAccount(accountId: string) {
  store.removeAccount(accountId);
  expanded.value.delete(accountId);
  closeContextMenu();
}

const renamingAlias = ref<string | null>(null);
const aliasValue = ref("");

function startRenameAlias(accountId: string, current: string) {
  renamingAlias.value = accountId;
  aliasValue.value = current;
  closeContextMenu();
  setTimeout(() => {
    const el = document.getElementById(`alias-input-${accountId}`) as HTMLInputElement;
    el?.focus(); el?.select();
  }, 10);
}
function commitRenameAlias(accountId: string) {
  const alias = aliasValue.value.trim() || "Beanfun 帳號";
  store.updateAlias(accountId, alias);

  // Save alias memory keyed by sorted sub-account names
  const acc = store.accounts.find(a => a.id === accountId);
  if (acc && alias !== "Beanfun 帳號") {
    const key = acc.gameAccounts.map(g => g.sid).sort().join("|");
    const mem: Record<string, string> = JSON.parse(
      localStorage.getItem("kusei:alias_memory") ?? "{}"
    );
    mem[key] = alias;
    localStorage.setItem("kusei:alias_memory", JSON.stringify(mem));
  }

  renamingAlias.value = null;
}

// 帳號瀏覽器：點頭像開一個帶著這個帳號登入態的內建瀏覽器視窗。全 app 同時只有
// 一組（WebView2 共用 cookie 儲存區，兩個帳號同開會互相踩掉登入態）。
const openingBrowser = ref<Set<string>>(new Set());

async function openBrowser(account: BeanfunAccount) {
  if (!account.token) return;
  openingBrowser.value.add(account.id);
  try {
    await invoke("open_account_browser", {
      token: account.token,
      accountId: account.id,
      alias: account.alias,
    });
  } catch (e: unknown) {
    const raw = e instanceof Error ? e.message : String(e);
    if (raw.includes("BROWSER_STILL_OPEN")) {
      toast("已有其他帳號的瀏覽器開著，請先關閉它再開這個帳號", { kind: "error" });
      return;
    }
    const msg = cleanError(raw);
    if (msg === "SESSION_EXPIRED") {
      store.invalidateToken(account.id);
      toast("登入已失效，請重新掃描 QR Code", { kind: "error" });
    } else {
      toast(msg, { kind: "error" });
    }
  } finally {
    openingBrowser.value.delete(account.id);
  }
}

const proxyLaunching = ref(false);

// Proxy-login: read a gamaniagames:// launch URI someone shared (via Discord →
// clipboard) and hand it to the local GGM. The receiver needs only this app +
// GGM — no beanfun session. We validate the scheme so the button can never be
// coerced into opening arbitrary clipboard content.
async function proxyLaunch() {
  proxyLaunching.value = true;
  try {
    // 剪貼簿是空的、或裡面不是文字時，readText 是丟錯而不是回空字串——那跟
    // 「複製到別的東西」是同一件事，接住它才能講中文，不然使用者看到的是
    // 剪貼簿元件的英文訊息。
    let clip = "";
    try { clip = (await readText()).trim(); } catch { /* 當成沒複製 */ }
    if (!clip.startsWith("gamaniagames://")) {
      toast("剪貼簿沒有有效的登入金鑰，請先複製對方傳來的資料", { kind: "error" });
      return;
    }
    await invoke<string>("proxy_launch", { uri: clip, loginArea: gameResolution.value });
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
  } finally {
    proxyLaunching.value = false;
  }
}

const { mainAction } = useMainAction();
const { gameResolution } = useGameResolution();

// 「啟動遊戲」模式下那顆按鈕的兩種結局：遊戲沒開就開它，開著就問要不要強制關掉。
// 先問後端遊戲在不在，讓同一顆按鈕自己決定要做哪一件。
const gameBusy = ref(false);
const askKillGame = ref(false);

async function launchGame() {
  gameBusy.value = true;
  try {
    if (await invoke<boolean>("game_running")) {
      askKillGame.value = true;
      return;
    }
    await invoke("launch_game");
    toast("已啟動遊戲，請稍候");
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
  } finally {
    gameBusy.value = false;
  }
}

async function confirmKillGame() {
  askKillGame.value = false;
  try {
    await invoke("kill_game");
    toast("已關閉遊戲");
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
  }
}

// ─── 隱藏功能：批次匯出子帳號清單 ──────────────────────────────────────────────

const { isUnlocked } = useHidden();
const linkExportUnlocked = computed(() => isUnlocked("export"));
const otpExportUnlocked = computed(() => isUnlocked("export_otp"));

// 兩個隱藏功能走同一條批次路徑，差別只在每一列拿什麼、怎麼排。
type ExportKind = "link" | "otp";
const EXPORT_TITLE: Record<ExportKind, string> = {
  link: "批次匯出連結",
  otp: "批次匯出密碼",
};

// 連結和密碼都是 beanfun 當場產的，八分鐘後就失效。到期時間用「第一筆」起算：
// 第一筆最早死，用最後一筆會給出過度樂觀的死線。
const LINK_TTL_MS = 8 * 60 * 1000;

type ExportState = {
  kind: ExportKind;
  total: number;
  done: number;
  ok: number;
  running: boolean;
  stopped: boolean;
  error: string;
  copyError: string;
  firstAt: number | null;
  tsv: string;
  copied: boolean;
};

const exportState = ref<ExportState | null>(null);
const exportExpiresAt = computed(() =>
  exportState.value?.firstAt ? exportState.value.firstAt + LINK_TTL_MS : null
);
let stopRequested = false;

// 名稱裡有 Tab 或換行會把 Excel 的欄位切壞。來源理論上不會有，但破一次整張表就錯位。
function tsvCell(text: string) {
  return text.replace(/[\t\r\n]+/g, " ").trim();
}

// beanfun 偶爾會對某幾筆回一包「解得開但不是密碼」的東西（實測是 5381，也出現過
// 9 碼），隨機分佈、隔一下再要一次多半就正常。所以失敗的那一筆就地重試一次。
// 登入已失效也重試：啟動頁沒給資料一律算登出，單獨一筆沒回好不該賠掉整批。
// 真的失效也只多問這一次，之後 sessionDead 會擋掉剩下的。
const RETRY_DELAY_MS = 500;

async function fetchCell(kind: ExportKind, token: string, game: GameAccount): Promise<string> {
  const once = () =>
    kind === "link"
      ? invoke<string>("launch_uri_of", { token, accountSn: game.sn })
      : invoke<string>("otp_of", { token, accountSn: game.sn, accountSid: game.sid });
  try {
    return await once();
  } catch {
    await new Promise((r) => setTimeout(r, RETRY_DELAY_MS));
    return await once();
  }
}

async function runExport(account: BeanfunAccount, kind: ExportKind) {
  // token 抓一次就固定：批次要跑幾十秒，中間會撞上 App.vue 每八分鐘的 checkSessions，
  // 它一把 token 清成 null，後面每一筆就變成 Tauri 反序列化失敗而不是 SESSION_EXPIRED。
  const token = account.token;
  if (!token || exportState.value?.running) return;
  stopRequested = false;
  exportState.value = {
    kind,
    total: account.gameAccounts.length,
    done: 0, ok: 0,
    running: true, stopped: false,
    error: "", copyError: "", firstAt: null, tsv: "", copied: false,
  };
  // 取 ref 內的 proxy 來改，直接改原物件不會觸發畫面更新。
  const st = exportState.value;

  try {
    // 整批只暖一次：這個請求暖的是 session 的 game_zone 狀態，不是單一子帳號。
    await invoke("prime_game_zone", { token });
  } catch (e) {
    const msg = cleanError(e instanceof Error ? e.message : String(e));
    if (msg === "SESSION_EXPIRED") {
      store.invalidateToken(account.id);
      st.error = "登入已失效，請重新登入後再試";
    } else {
      st.error = msg;
    }
    st.running = false;
    return;
  }

  const rows: string[] = [];
  // session 一死，後面每一筆都注定失敗。照樣給它一列（行數要等於子帳號數，貼進
  // Excel 才看得出少了誰），但不再白打一次 API。
  let sessionDead = false;
  // 照畫面上排好的順序輸出——那個順序是使用者自己拖出來的。
  for (const game of account.gameAccounts) {
    if (stopRequested) {
      st.stopped = true;
      break;
    }
    const name = tsvCell(displayName(game));
    // 密碼版只有一欄，所以失敗也要佔一列——行數一旦少一列，後面整排就跟名字錯開了。
    const row = (cell: string) => (kind === "link" ? `${name}\t${cell}` : cell);
    if (sessionDead) {
      rows.push(row("取得失敗：登入已失效"));
      st.done += 1;
      continue;
    }
    try {
      const value = await fetchCell(kind, token, game);
      if (st.firstAt === null) st.firstAt = Date.now();
      rows.push(row(value));
      st.ok += 1;
    } catch (e) {
      // 失敗照樣佔一列，貼進 Excel 一眼看得出要重抓哪幾個。
      const msg = cleanError(e instanceof Error ? e.message : String(e));
      if (msg === "SESSION_EXPIRED") {
        // 綠燈得跟著滅：不然表上一整排失敗，卡片還寫著「已連線」。
        sessionDead = true;
        store.invalidateToken(account.id);
        rows.push(row("取得失敗：登入已失效"));
      } else {
        // 帶上原因：beanfun 拒絕兌換時會附一段回應，那是目前唯一能看到它為什麼
        // 拒絕的地方。訊息本身也要過 tsvCell，裡面有換行就會把表切壞。
        rows.push(row(`取得失敗：${tsvCell(msg).slice(0, 120)}`));
      }
    }
    st.done += 1;
  }

  st.tsv = rows.join("\r\n");
  if (st.tsv) {
    // 剪貼簿會被別的程式鎖住。沒接住的話這幾十筆連結就跟著這個函式一起消失，
    // 而八分鐘還在跑——所以失敗也要留著資料，讓「再複製一次」還按得到。
    try {
      await writeText(st.tsv);
      st.copied = true;
    } catch (e) {
      st.copyError = cleanError(e instanceof Error ? e.message : String(e));
    }
  }
  // 最後才收工：早一步放行「關閉」，使用者按下去會把還在寫的剪貼簿資料丟掉。
  st.running = false;
}

function stopExport() {
  stopRequested = true;
}

async function recopyExport() {
  const st = exportState.value;
  if (!st?.tsv) return;
  try {
    await writeText(st.tsv);
    st.copied = true;
    st.copyError = "";
    toast("已再複製一次");
  } catch (e) {
    st.copyError = cleanError(e instanceof Error ? e.message : String(e));
    toast("複製失敗，請先關掉可能佔用剪貼簿的程式", { kind: "error" });
  }
}

function closeExport() {
  exportState.value = null;
}

// Account-level drag (whole row, threshold-based)
const draggingAcc = ref<number | null>(null);
const dragTargetAcc = ref<number | null>(null);
const accDragState = ref<{ fromIdx: number; startX: number; startY: number; isDragging: boolean } | null>(null);
const suppressAccClick = ref<string | null>(null);

function onAccRowPointerDown(e: PointerEvent, idx: number) {
  if ((e.target as HTMLElement).closest('button, input')) return;
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  accDragState.value = { fromIdx: idx, startX: e.clientX, startY: e.clientY, isDragging: false };
  dragTargetAcc.value = idx;
}
function onAccRowPointerMove(e: PointerEvent) {
  if (!accDragState.value) return;
  const dist = Math.hypot(e.clientX - accDragState.value.startX, e.clientY - accDragState.value.startY);
  if (!accDragState.value.isDragging && dist > 8) {
    accDragState.value.isDragging = true;
    draggingAcc.value = accDragState.value.fromIdx;
  }
  if (accDragState.value.isDragging) {
    const el = document.elementFromPoint(e.clientX, e.clientY);
    const card = el?.closest('[data-acc-idx]') as HTMLElement | null;
    if (card?.dataset.accIdx !== undefined) dragTargetAcc.value = parseInt(card.dataset.accIdx);
  }
}
function onAccRowPointerUp(e: PointerEvent, accId: string) {
  if (!accDragState.value) return;
  if (accDragState.value.isDragging) {
    if (dragTargetAcc.value !== null && dragTargetAcc.value !== accDragState.value.fromIdx)
      store.moveAccount(accDragState.value.fromIdx, dragTargetAcc.value);
    draggingAcc.value = null;
    dragTargetAcc.value = null;
    suppressAccClick.value = accId;
    setTimeout(() => { suppressAccClick.value = null; }, 50);
  }
  (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
  accDragState.value = null;
}
function onAccRowClick(accId: string) {
  if (suppressAccClick.value === accId) return;
  toggleAccount(accId);
}

// Game-level drag
const dragging = ref<{ accountId: string; fromIdx: number } | null>(null);
const dragTarget = ref<number | null>(null);

function onPointerDown(e: PointerEvent, accountId: string, idx: number) {
  e.preventDefault();
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  dragging.value = { accountId, fromIdx: idx };
  dragTarget.value = idx;
}

function onPointerMove(e: PointerEvent, accountId: string) {
  if (!dragging.value || dragging.value.accountId !== accountId) return;
  const el = document.elementFromPoint(e.clientX, e.clientY);
  const item = el?.closest('[data-game-idx]') as HTMLElement | null;
  if (item?.dataset.gameIdx !== undefined) {
    dragTarget.value = parseInt(item.dataset.gameIdx);
  }
}

function onPointerUp(e: PointerEvent, accountId: string) {
  if (dragging.value?.accountId === accountId && dragTarget.value !== null
      && dragTarget.value !== dragging.value.fromIdx) {
    store.moveGameAccount(accountId, dragging.value.fromIdx, dragTarget.value);
    persistGameOrder(accountId);
  }
  (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
  dragging.value = null;
  dragTarget.value = null;
}

// Persist the sub-account (game account) order by sid so the arrangement is
// restored next launch. Keyed by the account's game-set (sorted sids) — the same
// keying the alias memory uses — since beanfun accounts get a fresh random id
// each time they are re-added.
function persistGameOrder(accountId: string) {
  const acc = store.accounts.find(a => a.id === accountId);
  if (!acc) return;
  const key = acc.gameAccounts.map(g => g.sid).slice().sort().join("|");
  const mem: Record<string, string[]> = JSON.parse(
    localStorage.getItem("kusei:suborder_memory") ?? "{}"
  );
  mem[key] = acc.gameAccounts.map(g => g.sid);
  localStorage.setItem("kusei:suborder_memory", JSON.stringify(mem));
}

function cancelDrag() {
  dragging.value = null;
  dragTarget.value = null;
}

const renaming = ref<{ accountId: string; sn: string } | null>(null);
const renameValue = ref("");
const copiedOtp = ref<Set<string>>(new Set());   // 分享登入 (copy launch URI)
const loadingOtp = ref<Set<string>>(new Set());
const copiedAccount = ref<Set<string>>(new Set()); // 帳號 (copy account id)
const copiedPwd = ref<Set<string>>(new Set());     // 密碼 (copy OTP)
const loadingPwd = ref<Set<string>>(new Set());
const errorMap = ref<Record<string, string>>({});

function toggleAccount(id: string) {
  if (expanded.value.has(id)) expanded.value.delete(id);
  else expanded.value.add(id);
}

function startRename(accountId: string, sn: string, current: string) {
  renaming.value = { accountId, sn };
  renameValue.value = current;
  setTimeout(() => {
    const el = document.getElementById(`rename-${sn}`) as HTMLInputElement;
    el?.focus(); el?.select();
  }, 10);
}

function commitRename(accountId: string, sn: string) {
  const trimmed = renameValue.value.trim();
  store.updateGameName(accountId, sn, trimmed);
  renaming.value = null;

  const acc = store.accounts.find(a => a.id === accountId);
  const game = acc?.gameAccounts.find(g => g.sn === sn);
  if (game) {
    const mem: Record<string, string> = JSON.parse(
      localStorage.getItem("kusei:name_memory") ?? "{}"
    );
    if (trimmed) {
      mem[game.sid] = trimmed;
    } else {
      delete mem[game.sid];
    }
    localStorage.setItem("kusei:name_memory", JSON.stringify(mem));
  }
}

const { shareKeyToDiscord } = useDiscordShare();

async function shareLaunch(account: BeanfunAccount, game: { sn: string; sname: string; localName: string | null }) {
  const sn = game.sn;
  if (!account.token) { errorMap.value[sn] = "SESSION_EXPIRED"; return; }
  loadingOtp.value.add(sn);
  errorMap.value[sn] = "";
  try {
    const uri = await invoke<string>('get_launch_uri', {
      token: account.token,
      accountSn: sn,
    });
    await writeText(uri);
    store.markUsed(sn);
    copiedOtp.value.add(sn);
    setTimeout(() => copiedOtp.value.delete(sn), 1800);

    // 剪貼簿已經拿到金鑰了，Discord 這段是額外的——傳不出去也不影響 ✓。
    if (shareKeyToDiscord.value) {
      const sent = await sendEmbed({
        title: `久世登入器 · 帳號名稱：${displayName(game)}`,
        // 只有金鑰包 code block：說明留白話文字，複製鈕才只有一顆、不會點錯
        description: `右上角點一下即可複製金鑰，再到登入器按「代理登入」\n\`\`\`\n${uri}\n\`\`\``,
        color: EMBED_COLOR_KEY,
      });
      toast(
        sent
          ? "已複製金鑰，並傳送到 Discord 頻道"
          : "已複製金鑰，但傳送到 Discord 失敗",
        sent ? undefined : { kind: "error" }
      );
    }
  } catch (e: unknown) {
    const raw = e instanceof Error ? e.message : String(e);
    const msg = cleanError(raw);
    if (msg === "SESSION_EXPIRED") {
      store.invalidateToken(account.id);
      errorMap.value[sn] = "SESSION_EXPIRED";
    } else {
      errorMap.value[sn] = msg;
    }
  } finally {
    loadingOtp.value.delete(sn);
  }
}

function displayName(game: { sname: string; localName: string | null }) {
  return game.localName || game.sname;
}

async function copyAccountId(sid: string, sn: string) {
  await writeText(sid);
  toast("已複製帳號");
  copiedAccount.value.add(sn);
  setTimeout(() => copiedAccount.value.delete(sn), 1800);
}

async function copyOtp(account: BeanfunAccount, game: { sn: string; sid: string; sname: string }) {
  if (!account.token) { errorMap.value[game.sn] = "SESSION_EXPIRED"; return; }
  loadingPwd.value.add(game.sn);
  errorMap.value[game.sn] = "";
  try {
    const r = await invoke<{ sid: string; otp: string }>("get_otp", {
      token: account.token,
      accountSn: game.sn,
      accountSid: game.sid,
      accountSname: game.sname,
    });
    await writeText(r.otp);
    toast("已複製密碼");
    store.markUsed(game.sn);
    copiedPwd.value.add(game.sn);
    setTimeout(() => copiedPwd.value.delete(game.sn), 1800);
  } catch (e: unknown) {
    const msg = cleanError(e instanceof Error ? e.message : String(e));
    if (msg === "SESSION_EXPIRED") {
      store.invalidateToken(account.id);
      errorMap.value[game.sn] = "SESSION_EXPIRED";
    } else {
      errorMap.value[game.sn] = msg;
    }
  } finally {
    loadingPwd.value.delete(game.sn);
  }
}

const autoLogging = ref<Set<string>>(new Set());
// value is the smart_launch outcome: "filled" (typed into a running game) or
// "launched" (started via GGM).
const sentMap = ref<Record<string, string>>({});

async function autoLogin(account: BeanfunAccount, game: { sn: string; sid: string; sname: string }) {
  if (!account.token) return;
  autoLogging.value.add(game.sn);
  errorMap.value[game.sn] = "";
  delete sentMap.value[game.sn];
  try {
    const outcome = await invoke<string>('smart_launch', {
      token: account.token,
      accountSn: game.sn,
      accountSid: game.sid,
      accountSname: game.sname,
      loginArea: gameResolution.value,
    });
    store.markUsed(game.sn);
    sentMap.value[game.sn] = outcome;
    setTimeout(() => delete sentMap.value[game.sn], 4000);
  } catch (e: unknown) {
    const raw = e instanceof Error ? e.message : String(e);
    const msg = cleanError(raw);
    if (msg === "SESSION_EXPIRED") {
      store.invalidateToken(account.id);
      errorMap.value[game.sn] = "SESSION_EXPIRED";
    } else {
      errorMap.value[game.sn] = msg;
    }
  } finally {
    autoLogging.value.delete(game.sn);
  }
}


// Whether a session is dead is the backend's call — it asks beanfun before
// reporting SESSION_EXPIRED, so the sentinel is the only thing that means
// "logged out" here. Guessing that from the message text as well (jQuery / long
// polling / OTP envelope rejected) could clear a token the server had just
// confirmed was fine, and two of those strings belonged to the retired v1 flow
// and can no longer occur. What is left is only tidying an unreadable message.
function cleanError(msg: string): string {
  if (msg.includes("SESSION_EXPIRED")) return "SESSION_EXPIRED";
  if (msg.length > 100 || msg.includes("<!DOCTYPE") || msg.includes("<html")) {
    return "伺服器回應異常，請稍後再試";
  }
  return msg;
}
</script>

<template>
  <div class="page-layout">
  <div class="scroll" @contextmenu.prevent="openPageMenu">
    <div v-if="store.accounts.length === 0" class="empty">
      <div class="empty-icon">
        <svg viewBox="0 0 40 40" fill="none" xmlns="http://www.w3.org/2000/svg" width="40" height="40">
          <circle cx="20" cy="14" r="7" stroke="currentColor" stroke-width="1.5"/>
          <path d="M6 36c0-7.732 6.268-14 14-14s14 6.268 14 14" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
        </svg>
      </div>
      <div class="empty-txt">尚無帳號</div>
      <div class="empty-sub">點下方新增 Beanfun 帳號</div>
    </div>

    <div
      v-for="(acc, accIdx) in store.accounts" :key="acc.id"
      class="card"
      :data-acc-idx="accIdx"
      @contextmenu.stop.prevent
      :class="{
        'acc-drag-over': draggingAcc !== null && dragTargetAcc === accIdx && draggingAcc !== accIdx,
        'acc-is-dragging': draggingAcc === accIdx
      }"
    >
      <div class="acc-row"
        @pointerdown="onAccRowPointerDown($event, accIdx)"
        @pointermove="onAccRowPointerMove"
        @pointerup="onAccRowPointerUp($event, acc.id)"
        @pointercancel="accDragState = null; draggingAcc = null; dragTargetAcc = null"
        @click="onAccRowClick(acc.id)"
        @contextmenu.prevent="openContextMenu($event, acc.id)"
      >
        <!-- 頭像就是開啟帳號瀏覽器的按鈕；hover 才浮出地球圖示，平時保持頭像原貌 -->
        <button class="av" :disabled="!acc.token || openingBrowser.has(acc.id)"
          :data-tip="acc.token ? '開啟帳號瀏覽器' : '已斷線，請重新登入'"
          :style="{ background: `hsl(${hue(acc)},40%,18%)`, color: `hsl(${hue(acc)},70%,70%)` }"
          @click.stop="openBrowser(acc)">
          <img src="/avatar.png" class="av-icon" />
          <span v-if="openingBrowser.has(acc.id)" class="av-overlay busy">
            <span class="spin"></span>
          </span>
          <span v-else-if="acc.token" class="av-overlay">
            <svg viewBox="0 0 16 16" fill="none" width="16" height="16">
              <circle cx="8" cy="8" r="6.25" stroke="currentColor" stroke-width="1.4"/>
              <path d="M1.75 8h12.5" stroke="currentColor" stroke-width="1.4"/>
              <path d="M8 1.75c1.7 1.7 2.6 3.85 2.6 6.25S9.7 12.55 8 14.25C6.3 12.55 5.4 10.4 5.4 8S6.3 3.45 8 1.75z"
                stroke="currentColor" stroke-width="1.4"/>
            </svg>
          </span>
        </button>
        <div class="acc-info">
          <template v-if="renamingAlias === acc.id">
            <input :id="`alias-input-${acc.id}`" v-model="aliasValue" class="alias-input"
              @keydown.enter="commitRenameAlias(acc.id)"
              @keydown.escape="renamingAlias = null"
              @blur="commitRenameAlias(acc.id)"
              @click.stop />
          </template>
          <template v-else>
            <span class="acc-name">{{ acc.alias }}</span>
            <button class="alias-rename-btn" @click.stop="startRenameAlias(acc.id, acc.alias)" data-tip="重新命名">
              <svg viewBox="0 0 16 16" fill="none" width="11" height="11">
                <path d="M11.5 2.5a1.414 1.414 0 0 1 2 2L5 13H3v-2L11.5 2.5z"
                  stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
              </svg>
            </button>
          </template>
        </div>
        <div class="acc-right">
          <button v-if="otpExportUnlocked && acc.token" class="btn-pill auto-btn"
            :disabled="exportState?.running" @click.stop="runExport(acc, 'otp')"
            data-tip="批次匯出子帳號密碼">
            <svg viewBox="0 0 16 16" fill="none" width="13" height="13">
              <circle cx="5.6" cy="10.4" r="3.1" stroke="currentColor" stroke-width="1.4"/>
              <path d="M7.9 8.1L13.5 2.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
              <path d="M11.4 4.6l1.7 1.7M13.1 2.9l1.4 1.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
            </svg>
          </button>
          <button v-if="linkExportUnlocked && acc.token" class="btn-pill auto-btn acc-export"
            :disabled="exportState?.running" @click.stop="runExport(acc, 'link')"
            data-tip="批次匯出子帳號清單">
            <svg viewBox="0 0 16 16" fill="none" width="13" height="13">
              <path d="M10.5 2.5H13.5V5.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
              <path d="M13.5 2.5L8 8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
              <path d="M12 9.5v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
            </svg>
          </button>
          <div v-if="acc.token" class="dot on" data-tip="已連線"></div>
          <template v-else>
            <div class="dot off" data-tip="已斷線，請重新登入"></div>
            <button class="qr-rescan" @click.stop="$emit('reauth', acc.id)" data-tip="重新登入">
              <svg viewBox="0 0 16 16" fill="none" width="15" height="15">
                <path d="M5 1.5H2.5a1 1 0 0 0-1 1V5M11 1.5h2.5a1 1 0 0 1 1 1V5M5 14.5H2.5a1 1 0 0 1-1-1V11M11 14.5h2.5a1 1 0 0 0 1-1V11"
                  stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
                <rect x="4.5" y="4.5" width="7" height="7" rx="1" stroke="currentColor" stroke-width="1.3"/>
                <rect x="6.5" y="6.5" width="3" height="3" rx="0.5" fill="currentColor"/>
              </svg>
            </button>
          </template>
          <svg class="chev" :class="{ open: expanded.has(acc.id) }" viewBox="0 0 16 16" fill="none" width="14" height="14">
            <path d="M4 6l4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
          </svg>
        </div>
      </div>

      <div v-if="expanded.has(acc.id)" class="game-list">
        <div
          v-for="(game, idx) in acc.gameAccounts" :key="game.sn"
          class="game-item"
          :data-game-idx="idx"
          :class="{
            'drag-over': dragging?.accountId === acc.id && dragTarget === idx && dragging.fromIdx !== idx,
            'is-dragging': dragging?.accountId === acc.id && dragging.fromIdx === idx
          }"
        >
          <div class="game-row">
            <div
              class="drag-handle"
              :class="{ 'last-used': store.lastUsedSn === game.sn }"
              data-tip="拖移排序"
              @pointerdown="onPointerDown($event, acc.id, idx)"
              @pointermove="onPointerMove($event, acc.id)"
              @pointerup="onPointerUp($event, acc.id)"
              @pointercancel="cancelDrag"
            >
              <svg viewBox="0 0 10 16" fill="none" width="10" height="16">
                <circle cx="3" cy="4" r="1.2" fill="currentColor"/>
                <circle cx="7" cy="4" r="1.2" fill="currentColor"/>
                <circle cx="3" cy="8" r="1.2" fill="currentColor"/>
                <circle cx="7" cy="8" r="1.2" fill="currentColor"/>
                <circle cx="3" cy="12" r="1.2" fill="currentColor"/>
                <circle cx="7" cy="12" r="1.2" fill="currentColor"/>
              </svg>
            </div>
            <div class="game-name-wrap">
              <template v-if="renaming?.accountId === acc.id && renaming?.sn === game.sn">
                <input :id="`rename-${game.sn}`" v-model="renameValue" class="rename-input"
                  :placeholder="displayName(game)"
                  @keydown.enter="commitRename(acc.id, game.sn)"
                  @keydown.escape="renaming = null"
                  @blur="commitRename(acc.id, game.sn)" />
              </template>
              <template v-else>
                <span class="game-nm">{{ displayName(game) }}</span>
                <button class="rename-btn" @click.stop="startRename(acc.id, game.sn, displayName(game))" data-tip="改名">
                  <svg viewBox="0 0 16 16" fill="none" width="11" height="11">
                    <path d="M11.5 2.5a1.414 1.414 0 0 1 2 2L5 13H3v-2L11.5 2.5z"
                      stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
                  </svg>
                </button>
              </template>
            </div>

            <div class="btns">
              <button class="btn-pill" :class="{ done: copiedAccount.has(game.sn) }"
                data-tip="複製帳號 ID"
                @click.stop="copyAccountId(game.sid, game.sn)">
                {{ copiedAccount.has(game.sn) ? "✓" : "帳號" }}
              </button>
              <button class="btn-pill" :class="{ done: copiedPwd.has(game.sn) }"
                :disabled="!acc.token || loadingPwd.has(game.sn)"
                data-tip="取得並複製密碼 (OTP)"
                @click.stop="copyOtp(acc, game)">
                <span v-if="loadingPwd.has(game.sn)" class="spin"></span>
                <template v-else>{{ copiedPwd.has(game.sn) ? "✓" : "密碼" }}</template>
              </button>
              <button class="btn-pill auto-btn" :class="{ done: copiedOtp.has(game.sn) }"
                :disabled="!acc.token || loadingOtp.has(game.sn)"
                data-tip="複製此帳號的分享登入金鑰"
                @click.stop="shareLaunch(acc, game)">
                <span v-if="loadingOtp.has(game.sn)" class="spin"></span>
                <template v-else-if="copiedOtp.has(game.sn)">✓</template>
                <svg v-else viewBox="0 0 16 16" fill="none" width="13" height="13">
                  <path d="M10.5 2.5H13.5V5.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
                  <path d="M13.5 2.5L8 8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
                  <path d="M12 9.5v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
                </svg>
              </button>
              <button class="btn-pill auto-btn"
                :disabled="!acc.token || autoLogging.has(game.sn) || loadingPwd.has(game.sn)"
                @click.stop="autoLogin(acc, game)"
                data-tip="快速登入">
                <span v-if="autoLogging.has(game.sn)" class="spin"></span>
                <svg v-else viewBox="0 0 14 14" fill="none" width="12" height="12">
                  <path d="M6 2.5L11.5 7 6 11.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
                  <path d="M2 7h9" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
                </svg>
              </button>
            </div>
          </div>

          <!-- 只有 SESSION_EXPIRED 才是「要重新掃描」；其他錯誤照實說，否則會出現
               「說已失效、右上角卻還是綠點」這種自相矛盾的畫面 -->
          <div v-if="errorMap[game.sn]" class="err-row">
            {{ errorMap[game.sn] === "SESSION_EXPIRED" ? "登入已失效，請重新掃描" : errorMap[game.sn] }}
          </div>
          <div v-else-if="sentMap[game.sn]" class="sent-row">
            {{ sentMap[game.sn] === 'filled' ? '已填入此帳號的帳密' : '已啟動遊戲，請稍候' }}
          </div>
        </div>
      </div>
    </div>

    <template v-if="contextMenu">
      <!-- .stop：這兩塊都在 .scroll 裡面，冒上去會被當成又在空白處按了一次右鍵 -->
      <div class="ctx-overlay" @click="closeContextMenu" @contextmenu.prevent.stop="closeContextMenu"></div>
      <div class="ctx-menu" :style="menuStyle" @contextmenu.prevent.stop>
        <template v-if="contextMenu.accountId !== null">
          <button class="ctx-item" @click="startRenameAlias(contextMenu.accountId, store.accounts.find(a => a.id === contextMenu!.accountId)?.alias ?? '')">
            重新命名
          </button>
          <div class="ctx-sep"></div>
          <div class="ctx-caption">頭像底色</div>
          <div class="ctx-swatches">
            <button v-for="h in AVATAR_HUES" :key="h" class="ctx-swatch"
              :class="{ on: hue(store.accounts.find(a => a.id === contextMenu!.accountId)!) === h }"
              :style="{ background: `hsl(${h},40%,18%)`, color: `hsl(${h},70%,70%)` }"
              @click="setAvatarHue(contextMenu.accountId, h)"></button>
          </div>
          <div class="ctx-sep"></div>
          <button class="ctx-item danger" @click="deleteAccount(contextMenu.accountId)">
            帳號登出
          </button>
        </template>
        <button v-else class="ctx-item" @click="enterSafeMode">
          進入安全模式
        </button>
      </div>
    </template>
  </div>

  <ExportProgress
    v-if="exportState"
    :title="EXPORT_TITLE[exportState.kind]"
    :total="exportState.total"
    :done="exportState.done"
    :ok="exportState.ok"
    :running="exportState.running"
    :stopped="exportState.stopped"
    :error="exportState.error"
    :copy-error="exportState.copyError"
    :has-data="exportState.tsv.length > 0"
    :expires-at="exportExpiresAt"
    :copied="exportState.copied"
    @stop="stopExport"
    @recopy="recopyExport"
    @close="closeExport"
  />

  <div class="bottom-bar">
    <button class="btn-add" @click="$emit('addAccount')">
      <svg viewBox="0 0 16 16" fill="none" width="14" height="14">
        <path d="M8 3v10M3 8h10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
      </svg>
      新增帳號
    </button>
    <button v-if="mainAction === 'game'" class="btn-launch" :disabled="gameBusy" @click="launchGame"
      data-tip="開啟遊戲；遊戲已在執行時會詢問是否強制關閉">
      <span v-if="gameBusy" class="spin"></span>
      <svg v-else viewBox="0 0 16 16" fill="none" width="14" height="14">
        <path d="M5 3.5l7 4.5-7 4.5V3.5z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>
      </svg>
      啟動遊戲
    </button>
    <button v-else class="btn-launch" :disabled="proxyLaunching" @click="proxyLaunch"
      data-tip="讀取剪貼簿裡對方分享的登入連結並啟動遊戲">
      <span v-if="proxyLaunching" class="spin"></span>
      <svg v-else viewBox="0 0 16 16" fill="none" width="14" height="14">
        <path d="M10.5 2.5H13.5V5.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
        <path d="M13.5 2.5L8 8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
        <path d="M12 9.5v3a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
      代理登入
    </button>
  </div>

  <!-- v-if 在 Teleport 上，不在內容上：目標 .page-container 是 App.vue 畫的，
       MainPage 掛載當下還進不了 document，那時解析目標會落空，之後連
       離開主頁都會在 unmount 拋錯。要用的時候才掛，目標必定已經在。 -->
  <Teleport v-if="askKillGame" to=".page-container">
    <div class="kill-overlay" @click.self="askKillGame = false">
      <div class="kill-card">
        <div class="kill-title">遊戲正在執行中</div>
        <div class="kill-body">要強制關閉遊戲嗎？遊戲會直接被結束，未儲存的動作不會保留。</div>
        <div class="kill-actions">
          <button class="kill-btn" @click="askKillGame = false">取消</button>
          <button class="kill-btn danger" @click="confirmKillGame">強制關閉</button>
        </div>
      </div>
    </div>
  </Teleport>


  </div>
</template>

<style scoped>
.page-layout {
  display: flex;
  flex-direction: column;
  flex: 1;
  overflow: hidden;
}

.scroll {
  padding: 16px 14px 8px;
  display: flex;
  flex-direction: column;
  gap: 7px;
  overflow-y: auto;
  flex: 1;
}

/* Empty */
.empty {
  display: flex; flex-direction: column; align-items: center;
  gap: 8px; padding: 36px 0 28px; color: var(--text3);
}
.empty-icon { opacity: 0.4; }
.empty-txt { font-size: 14px; font-weight: 500; color: var(--text2); }
.empty-sub { font-size: 12px; }

/* Card */
.card {
  background: var(--surface);
  border: var(--card-border);
  border-radius: 12px;
  overflow: hidden;
  flex-shrink: 0;
  box-shadow: var(--card-shadow);
  backdrop-filter: var(--card-filter);
  -webkit-backdrop-filter: var(--card-filter);
}

.card.acc-drag-over { box-shadow: inset 0 0 0 1px var(--border), var(--card-shadow); background: var(--hover-tint); }
.card.acc-is-dragging { opacity: 0.4; }

.acc-row {
  display: flex; align-items: center; gap: 10px;
  padding: 11px 13px; cursor: grab;
  touch-action: none;
  transition: background 0.15s;
}
.acc-row:hover { background: var(--hover-tint); }
.acc-row:hover .alias-rename-btn { opacity: 1; }
.acc-is-dragging .acc-row { cursor: grabbing; }

.alias-rename-btn {
  background: none; border: none; padding: 3px;
  color: var(--text3); border-radius: 4px;
  opacity: 0; transition: opacity 0.12s, background 0.12s;
  display: flex; align-items: center; flex-shrink: 0;
  margin-left: 2px;
}
.alias-rename-btn:hover { background: var(--glass-hover); color: var(--text2); opacity: 1; }

.av {
  position: relative;
  width: 34px; height: 34px; border-radius: 50%; flex-shrink: 0;
  display: flex; align-items: center; justify-content: center;
  font-size: 13px; font-weight: 600;
  overflow: hidden;
  border: none; padding: 0;
}
.av-icon {
  width: 100%; height: 100%; object-fit: cover;
}

.ctx-caption {
  padding: 7px 10px 0; font-size: 12px; line-height: 17px; color: var(--text3);
}
.ctx-swatches {
  display: flex; gap: 3px; padding: 4px 10px 7px;
}
.ctx-swatch {
  width: 16px; height: 16px; flex: none; padding: 0;
  border: none; border-radius: 50%;
  box-shadow: inset 0 0 0 1.5px currentColor;
  transition: transform 0.12s;
}
.ctx-swatch:hover { transform: scale(1.15); }
.ctx-swatch.on { box-shadow: inset 0 0 0 1.5px currentColor, 0 0 0 2px var(--ctx-menu-bg), 0 0 0 3.5px var(--text2); }

/* 蓋在頭像上的地球圖示：只在 hover 浮出，讓頭像平時維持原本的樣子 */
.av-overlay {
  position: absolute; inset: 0;
  display: flex; align-items: center; justify-content: center;
  background: rgba(0, 0, 0, 0.55);
  color: #fff;
  opacity: 0; transition: opacity 0.15s;
}
.av:hover:not(:disabled) .av-overlay { opacity: 1; }
.av-overlay.busy { opacity: 1; }
.av:disabled { cursor: default; }

.acc-info { flex: 1; min-width: 0; display: flex; align-items: center; gap: 5px; }
.acc-name {
  font-size: 14px; font-weight: 500; color: var(--text);
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}

.alias-input {
  background: var(--input-bg); border: 1px solid var(--input-border);
  border-radius: 6px; padding: 3px 8px; font-size: 14px; font-weight: 500;
  color: var(--text); outline: none; width: 140px;
}

.acc-right { display: flex; align-items: center; gap: 7px; }

.dot { width: 6px; height: 6px; border-radius: 50%; flex-shrink: 0; }
.dot.on { background: var(--green); box-shadow: 0 0 6px rgba(50,215,75,0.45); }
.dot.off { background: var(--red); box-shadow: 0 0 6px rgba(255,69,58,0.5); animation: blink 1.4s ease-in-out infinite; }
@keyframes blink { 0%,100% { opacity: 1; } 50% { opacity: 0.35; } }

.qr-rescan {
  background: none; border: none; padding: 2px;
  color: var(--warn); border-radius: 4px;
  display: flex; align-items: center;
  transition: background 0.12s, color 0.12s;
}
.qr-rescan:hover { background: rgba(255,159,10,0.12); }

.acc-browser-btn {
  background: none; border: none; padding: 3px;
  color: var(--text3); border-radius: 5px;
  display: flex; align-items: center; justify-content: center;
  transition: background 0.12s, color 0.12s;
}
.acc-browser-btn:hover:not(:disabled) { background: var(--glass-hover); color: var(--text2); }
.acc-browser-btn:disabled { opacity: 0.3; cursor: default; }

/* 往左 3px：這顆與子帳號列的「分享登入」同寬，右緣再差 3px 就切齊——
   .acc-right 右邊是 dot(6)+chev(14)+兩個 gap(7) = 34，子帳號列那邊是 32+gap(5) = 37。 */
.acc-export { margin-right: 3px; }

.chev { color: var(--text3); transition: transform 0.2s ease; }
.chev.open { transform: rotate(180deg); }

/* Game list */
.game-list { border-top: 1px solid var(--border2); }
.game-item { border-bottom: 1px solid var(--border2); }
.game-item:last-child { border-bottom: none; }

.game-item.drag-over { background: var(--hover-tint); box-shadow: inset 0 0 0 1px var(--border); }
.game-item.is-dragging { opacity: 0.4; }

.game-row {
  display: flex; align-items: center; justify-content: space-between;
  padding: 9px 13px; gap: 8px;
  transition: background 0.12s;
}
.game-row:hover { background: var(--hover-tint); }
.game-row:hover .rename-btn { opacity: 1; }
.game-row:hover .drag-handle { opacity: 1; }

.drag-handle {
  flex-shrink: 0;
  color: var(--text3);
  opacity: 0.25;
  cursor: grab;
  display: flex;
  align-items: center;
  padding: 2px 4px 2px 0;
  touch-action: none;
  transition: opacity 0.12s;
}
.game-row:hover .drag-handle { opacity: 0.6; }
.drag-handle:hover { opacity: 1 !important; }
.drag-handle:active { cursor: grabbing; opacity: 1 !important; }
.game-row .drag-handle.last-used { color: var(--last-used); opacity: 1; }

.game-name-wrap {
  display: flex; align-items: center; gap: 5px; flex: 1; min-width: 0;
}
.game-nm {
  font-size: 13px; font-weight: 500; color: var(--text);
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.rename-btn {
  background: none; border: none; padding: 3px;
  color: var(--text3); border-radius: 4px;
  opacity: 0; transition: opacity 0.12s, background 0.12s;
  display: flex; align-items: center; flex-shrink: 0;
}
.rename-btn:hover { background: var(--glass-hover); color: var(--text2); opacity: 1; }

.rename-input {
  background: var(--input-bg); border: 1px solid var(--input-border);
  border-radius: 6px; padding: 4px 8px; font-size: 13px;
  color: var(--text); outline: none; width: 120px;
}

.btns { display: flex; gap: 5px; flex-shrink: 0; }

.btn-pill {
  border: 1px solid var(--border);
  background: var(--glass);
  border-radius: 20px;
  padding: 5px 14px;
  font-size: 12px;
  font-weight: 500;
  color: var(--text2);
  transition: background 0.15s, color 0.15s, border-color 0.15s;
  min-width: 52px;
  text-align: center;
}
.btn-pill:hover { background: var(--glass-hover); color: var(--text); border-color: var(--pill-hover-border); }
.btn-pill.primary { color: var(--text2); border-color: var(--border); background: var(--glass); }
.btn-pill.primary:hover { background: var(--glass-hover); color: var(--text); border-color: var(--pill-hover-border); }
.btn-pill:disabled { opacity: 0.3; cursor: default; }
.btn-pill.done { color: var(--green); border-color: rgba(52,199,89,0.3); background: rgba(52,199,89,0.08); }
.btn-pill.auto-btn { min-width: 32px; padding: 5px 8px; }


.err-row  { font-size: 11px; color: var(--warn);  padding: 5px 13px 7px 20px; }
.sent-row { font-size: 11px; color: var(--text3); padding: 5px 13px 7px 20px; font-variant-numeric: tabular-nums; }

/* Bottom bar buttons */
.btn-add {
  flex: 1;
  display: flex; align-items: center; justify-content: center;
  gap: 7px; padding: 12px;
  background: var(--surface); border: 1px solid var(--border);
  border-radius: 12px; font-size: 14px; font-weight: 500;
  color: var(--text2); transition: background 0.15s, color 0.15s, border-color 0.15s;
}
.btn-add:hover { background: var(--surface2); color: var(--text); }

.btn-launch {
  flex: 1;
  display: flex; align-items: center; justify-content: center;
  gap: 6px; padding: 12px;
  background: var(--surface); border: 1px solid var(--border);
  border-radius: 12px; font-size: 14px; font-weight: 500;
  color: var(--text2); transition: background 0.15s, color 0.15s;
}
.btn-launch:hover:not(:disabled) { background: var(--surface2); color: var(--text); }
.btn-launch:disabled { opacity: 0.3; cursor: default; }

/* 確認框：absolute 不是 fixed，Teleport 到 .page-container 蓋住標題列以下（同
   批次匯出的遮罩），圓角交給視窗外框裁。 */
.kill-overlay {
  position: absolute;
  inset: 0;
  z-index: 2100;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  background: rgba(0, 0, 0, 0.42);
  backdrop-filter: blur(3px);
  -webkit-backdrop-filter: blur(3px);
}
.kill-card {
  width: 100%;
  max-width: 300px;
  background: var(--float);
  border: 1px solid var(--border);
  border-radius: 14px;
  padding: 20px;
  box-shadow: var(--ctx-shadow);
}
.kill-title {
  font-size: 15px;
  font-weight: 600;
  color: var(--text);
  margin-bottom: 10px;
}
.kill-body {
  font-size: 13px;
  line-height: 1.6;
  color: var(--text2);
  margin-bottom: 18px;
}
.kill-actions { display: flex; gap: 8px; }
.kill-btn {
  flex: 1;
  padding: 10px;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--surface2);
  font-size: 13px;
  font-weight: 500;
  color: var(--text2);
  transition: background 0.12s, color 0.12s;
}
.kill-btn:hover { background: var(--surface3); color: var(--text); }
.kill-btn.danger { color: var(--red); }
.kill-btn.danger:hover { background: rgba(255,69,58,0.15); }
</style>
