<script setup lang="ts">
import { ref, computed, onMounted, onUnmounted, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { getVersion } from "@tauri-apps/api/app";
import { toast } from "../composables/useToast";
import { useTheme } from "../composables/useTheme";
import { useMainAction, type MainAction } from "../composables/useMainAction";
import { useDiscordShare } from "../composables/useDiscord";
import { useMinimizeMode } from "../composables/useMinimizeMode";
import { useGameResolution, GAME_RESOLUTIONS } from "../composables/useGameResolution";
import { useSafeMode } from "../composables/useSafeMode";
import HiddenKeyDialog from "../components/HiddenKeyDialog.vue";
import SafeSettingsDialog from "../components/SafeSettingsDialog.vue";
import PillToggle from "../components/PillToggle.vue";

const DEV_SERVER_URL = "https://discord.gg/eb7UhAUHnQ";
const GITHUB_URL = "https://github.com/xense999";
const KZ_MANA_URL = "https://github.com/xense999/kz-mana";

const emit = defineEmits<{ back: [] }>();

const { theme, setTheme, classic, setClassic } = useTheme();
function toggleTheme() {
  setTheme(theme.value === "dark" ? "neutral" : "dark");
}
const { mainAction, setMainAction } = useMainAction();

// 主畫面在另一頁，切換的結果當下看不到，所以就地說一聲那顆按鈕變成什麼了。
const MAIN_ACTION_LABEL: Record<MainAction, string> = {
  proxy: "代理登入",
  game: "啟動遊戲",
};

const MAIN_ACTION_OPTIONS: { value: MainAction; label: string; tip: string }[] = [
  { value: "proxy", label: "登入", tip: "主畫面按鈕＝代理登入：讀取剪貼簿裡對方分享的登入連結並啟動遊戲" },
  { value: "game", label: "啟動", tip: "主畫面按鈕＝啟動遊戲：直接開啟遊戲；遊戲已在執行時改為詢問是否強制關閉" },
];

function chooseMainAction(a: MainAction) {
  if (mainAction.value === a) return;
  setMainAction(a);
  toast(`右下角按鈕已切換成 ${MAIN_ACTION_LABEL[a]}`);
}

const { minimizeToTray, setMinimizeToTray } = useMinimizeMode();

async function toggleMinimizeToTray() {
  try {
    await setMinimizeToTray(!minimizeToTray.value);
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
  }
}

const WEBHOOK_KEY = "kusei:discord_webhook";

const webhookUrl = ref("");
const gamePath = ref("");
const saved = ref(false);

// 折疊卡片一次只展開一張：點開另一張時前一張自動收起。
type FoldCard = "system" | "safe" | "notify" | "gamePath";
const openCard = ref<FoldCard | null>(null);

function toggleCard(c: FoldCard) {
  openCard.value = openCard.value === c ? null : c;
  resMenuOpen.value = false;
}

const { hasPin, lock } = useSafeMode();
const showSafeSettings = ref(false);

async function enterSafeMode() {
  try {
    await lock();
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
  }
}

const { gameResolution, setGameResolution } = useGameResolution();
const resMenuOpen = ref(false);
const resPickerEl = ref<HTMLElement | null>(null);

function resLabel(r: readonly [number, number] | null) {
  return r ? `${r[0]} × ${r[1]}` : "自動";
}

function chooseResolution(r: readonly [number, number] | null) {
  setGameResolution(r);
  resMenuOpen.value = false;
}

function closeResMenuOutside(e: PointerEvent) {
  if (resMenuOpen.value && !resPickerEl.value?.contains(e.target as Node)) resMenuOpen.value = false;
}

const showAbout = ref(false);
const appVersion = ref("");

// 標題連點五下才顯示的暗門。限時是為了讓「隔幾天各點一下」不會累積成解鎖——
// 只有刻意的連點才算。兩個暗門各自計數，交叉亂點不會互相湊數。
const TAP_WINDOW_MS = 1500;
const TAP_TARGET = 5;
const { unlocked, shareKeyToDiscord, unlockAdvanced, lockAdvanced, setShareKeyToDiscord } = useDiscordShare();

function tapGate(onReach: () => void) {
  let count = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  return () => {
    count += 1;
    clearTimeout(timer);
    if (count >= TAP_TARGET) {
      count = 0;
      onReach();
      return;
    }
    timer = setTimeout(() => { count = 0; }, TAP_WINDOW_MS);
  };
}

const shareKeyDisabled = computed(() => !webhookUrl.value.trim());
const shareKeyHint = computed(() =>
  shareKeyDisabled.value
    ? "請先點開這張卡片，填入 Discord Webhook 網址"
    : "開啟後，按子帳號的「分享登入金鑰」時會同步把金鑰傳到這張卡片裡設定的 Discord 頻道。"
);

const onNotifyTitleTap = tapGate(() => {
  if (unlocked.value) {
    lockAdvanced();
    toast("已隱藏進階選項");
  } else {
    unlockAdvanced();
    toast("已開啟進階選項");
  }
});

// 「主題」標籤連點五下＝隱藏功能密鑰。跟上面那個暗門各管各的。
const showHiddenKey = ref(false);
const onThemeTitleTap = tapGate(() => { showHiddenKey.value = true; });

function toggleShareKey() {
  if (shareKeyDisabled.value) return;
  setShareKeyToDiscord(!shareKeyToDiscord.value);
}

onUnmounted(() => document.removeEventListener("pointerdown", closeResMenuOutside));

onMounted(async () => {
  document.addEventListener("pointerdown", closeResMenuOutside);
  webhookUrl.value = localStorage.getItem(WEBHOOK_KEY) ?? "";
  // onMounted 之後才掛 watch，否則初始化那次讀取會反過來寫一次 localStorage
  watch(webhookUrl, (v) => {
    const wh = v.trim();
    if (wh) localStorage.setItem(WEBHOOK_KEY, wh);
    else localStorage.removeItem(WEBHOOK_KEY);
  });
  try { gamePath.value = await invoke<string>("get_game_path"); } catch { /* ignore */ }
  try { appVersion.value = await getVersion(); } catch { /* ignore */ }
});

async function openUrl(url: string) {
  try { await invoke("open_url", { url }); } catch { /* ignore */ }
}

type UpdateInfo = { current: string; latest: string; has_update: boolean; url: string; exe_url: string; notes: string };
type UpdateState = "idle" | "checking" | "latest" | "available" | "downloading";

const updateState = ref<UpdateState>("idle");
const latestVersion = ref("");
const updateUrl = ref("");
const updateExeUrl = ref("");
const updateProgress = ref(0);

const updateBtnText = computed(() => {
  switch (updateState.value) {
    case "checking": return "檢查中…";
    case "latest": return "已是最新版";
    case "available": return `更新到 v${latestVersion.value}`;
    case "downloading":
      return updateProgress.value > 0 ? `更新中 ${updateProgress.value}%` : "更新中…";
    default: return "檢查更新";
  }
});

// 一顆按鈕兩段：先「檢查更新」；查到新版後變成「更新到 vX」，再點一次才下載安裝。
async function onUpdateClick() {
  if (updateState.value === "available") return runUpdate();
  if (updateState.value === "checking" || updateState.value === "downloading") return;

  updateState.value = "checking";
  try {
    const u = await invoke<UpdateInfo>("check_app_update");
    if (u.has_update && (u.exe_url || u.url)) {
      latestVersion.value = u.latest;
      updateUrl.value = u.url;
      updateExeUrl.value = u.exe_url;
      updateState.value = "available";
    } else {
      updateState.value = "latest";
      setTimeout(() => { if (updateState.value === "latest") updateState.value = "idle"; }, 2500);
    }
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
    updateState.value = "idle";
  }
}

// 有裸執行檔就地換掉再自動重開；舊版沒附裸檔的才退回跑安裝程式。
async function runUpdate() {
  updateState.value = "downloading";
  updateProgress.value = 0;

  if (!updateExeUrl.value) {
    try {
      await invoke("update_app", { url: updateUrl.value });
      toast("已開始下載並開啟安裝程式，請依畫面指示完成更新", { ms: 4000 });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { kind: "error" });
      updateState.value = "available";
    }
    return;
  }

  const stop = await listen<[number, number]>("update-progress", (e) => {
    const [done, total] = e.payload;
    if (total > 0) updateProgress.value = Math.round((done / total) * 100);
  });
  try {
    await invoke("update_app_inplace", { url: updateExeUrl.value });
    toast("更新完成，正在重新啟動…", { ms: 4000 });
  } catch (e) {
    toast(e instanceof Error ? e.message : String(e), { kind: "error" });
    updateState.value = "available";
  } finally {
    stop();
  }
}

async function browse() {
  const sel = await open({
    multiple: false,
    filters: [{ name: "MapleStory.exe", extensions: ["exe"] }],
  });
  if (typeof sel === "string") gamePath.value = sel;
}

async function save() {
  const gp = gamePath.value.trim();
  if (gp) {
    try {
      await invoke("set_game_path", { path: gp });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { kind: "error" });
      return;
    }
  }

  saved.value = true;
  setTimeout(() => emit('back'), 500);
}

async function supportAuthor() {
  try {
    await invoke("open_url", { url: "https://portaly.cc/xense999/support" });
  } catch (e) {
    console.error(e);
  }
}
</script>

<template>
  <div class="settings-page">

    <div class="scroll-area">
      <div class="card lg">
        <div class="row">
          <span class="row-title tappable" @click="onThemeTitleTap">主題</span>
          <div class="theme-btns">
            <button type="button" class="theme-btn" data-tip="切換亮色／暗色" aria-label="切換亮色／暗色" @click="toggleTheme">
              <svg class="sun" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <circle cx="12" cy="12" r="4.5" fill="currentColor" />
                <path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
              </svg>
              <svg class="moon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1z" />
              </svg>
            </button>
            <button
              type="button"
              class="theme-btn fog"
              data-tip="切換經典配色"
              aria-label="切換經典配色"
              :aria-pressed="classic"
              @click="setClassic(!classic)"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <path d="M4 8h16" />
                <path d="M4 12h16" stroke-opacity="0.75" />
                <path d="M4 16h16" stroke-opacity="0.5" />
              </svg>
            </button>
          </div>
        </div>
      </div>

      <!-- 設一次就不太會再動的幾張：平常只露標題，點標題列才展開 -->
      <!-- 遊戲解析度的下拉清單要浮出卡片外，這張不能裁切 -->
      <div class="card lg unclipped" :class="{ unfolded: openCard === 'system' }">
        <div class="row foldhead" @click="toggleCard('system')">
          <span class="row-title">系統設定</span>
          <svg class="foldchev" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M2.5 4.5 6 8l3.5-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </div>
        <template v-if="openCard === 'system'">
          <div class="row-sep"></div>
          <div class="row">
            <span class="row-title">按鈕設定</span>
            <PillToggle :model-value="mainAction" :options="MAIN_ACTION_OPTIONS" @update:model-value="chooseMainAction" />
          </div>
          <div class="row">
            <span class="row-title"
              data-tip="適用於擴展UI模式，若使用擴展UI，請選擇與遊戲設定相同的解析度；未使用則維持「自動」。">遊戲解析度</span>
            <div ref="resPickerEl" class="res-picker">
              <button type="button" class="res-btn" :class="{ on: resMenuOpen }" @click="resMenuOpen = !resMenuOpen">
                <span>{{ resLabel(gameResolution) }}</span>
                <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
                  <path d="M2.5 4.5 6 8l3.5-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
                </svg>
              </button>
              <ul v-if="resMenuOpen" class="res-menu">
                <li class="res-row" :class="{ active: !gameResolution }" @click="chooseResolution(null)">自動</li>
                <li v-for="r in GAME_RESOLUTIONS" :key="`${r[0]}x${r[1]}`"
                  class="res-row" :class="{ active: resLabel(gameResolution) === resLabel(r) }" @click="chooseResolution(r)">
                  {{ resLabel(r) }}
                </li>
              </ul>
            </div>
          </div>
          <div class="row">
            <span class="row-title">縮小到通知列</span>
            <button
              class="pill-switch"
              role="switch"
              :class="{ on: minimizeToTray }"
              :aria-checked="minimizeToTray"
              data-tip="開啟後，按縮小鈕會把主視窗收進右下角通知列；點圖示叫回來，對圖示按右鍵可結束。關閉鈕不受影響，一律直接結束"
              @click="toggleMinimizeToTray"
            >
              <span class="pill-knob"></span>
            </button>
          </div>
        </template>
      </div>

      <div class="card lg" :class="{ unfolded: openCard === 'notify' }">
        <div class="row foldhead" @click="toggleCard('notify')">
          <span class="row-title tappable" @click="onNotifyTitleTap" data-tip="設定後，登入器可把登入連結自動傳到你的 Discord 頻道。&#10;・QR 登入頁按「連結版本」→ 會把登入網址傳到頻道，方便在手機或其他裝置點開登入。&#10;設定方式：Discord 頻道 → 編輯頻道 → 整合 → Webhook → 建立，複製網址貼到下方欄位。">通知設定</span>
          <div class="foldend">
            <button
              v-if="unlocked"
              class="pill-switch"
              :class="{ on: shareKeyToDiscord && !shareKeyDisabled }"
              :disabled="shareKeyDisabled"
              :data-tip="shareKeyHint"
              @click.stop="toggleShareKey"
            >
              <span class="pill-knob"></span>
            </button>
            <svg class="foldchev" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
              <path d="M2.5 4.5 6 8l3.5-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
          </div>
        </div>
        <template v-if="openCard === 'notify'">
          <div class="row-sep"></div>
          <div class="path-row">
            <input
              v-model="webhookUrl"
              class="path-input"
              placeholder="https://discord.com/api/webhooks/..."
              spellcheck="false"
              data-tip="在 Discord 頻道設定 → 整合 → Webhook 中建立，複製連結後貼上。點選連結版本時會自動傳送登入連結到該頻道。"
            />
          </div>
        </template>
      </div>

      <div class="card lg" :class="{ unfolded: openCard === 'gamePath' }">
        <div class="row foldhead" @click="toggleCard('gamePath')">
          <span class="row-title">遊戲路徑</span>
          <svg class="foldchev" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M2.5 4.5 6 8l3.5-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </div>
        <template v-if="openCard === 'gamePath'">
          <div class="row-sep"></div>
          <div class="path-row">
            <input
              v-model="gamePath"
              class="path-input"
              placeholder="GGM 找不到遊戲時才需設定…"
              spellcheck="false"
            />
            <button class="btn-browse" @click="browse">瀏覽</button>
          </div>
        </template>
      </div>

      <div class="card lg" :class="{ unfolded: openCard === 'safe' }">
        <div class="row foldhead" @click="toggleCard('safe')">
          <span class="row-title">安全模式</span>
          <svg class="foldchev" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M2.5 4.5 6 8l3.5-3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </div>
        <template v-if="openCard === 'safe'">
          <div class="row-sep"></div>
          <div class="row">
            <span class="row-title">安全模式設定</span>
            <div class="row-btns">
              <button v-if="hasPin" class="btn-browse sm icon" @click="enterSafeMode"
                data-tip="立刻進入安全模式，輸入密碼才能繼續使用。已登入的帳號不會被登出">
                <svg viewBox="0 0 24 24" fill="none" width="14" height="14" aria-hidden="true">
                  <rect x="5" y="10.5" width="14" height="9.5" rx="2.5" stroke="currentColor" stroke-width="1.8"/>
                  <path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>
                </svg>
              </button>
              <button class="btn-browse sm" @click="showSafeSettings = true">設定</button>
            </div>
          </div>
        </template>
      </div>
    </div>

    <HiddenKeyDialog v-if="showHiddenKey" @close="showHiddenKey = false" />
    <SafeSettingsDialog v-if="showSafeSettings" @close="showSafeSettings = false" />

    <div class="bottom-bar">
      <button class="btn-save" :class="{ done: saved }" @click="save">
        {{ saved ? "已儲存 ✓" : "儲存" }}
      </button>
      <button class="btn-heart" @click="supportAuthor" data-tip="支持久世開發軟體">
        <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
          <path d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z"/>
        </svg>
      </button>
      <button class="btn-info" @click="showAbout = true" data-tip="關於">
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none">
          <circle cx="12" cy="12" r="9.25" stroke="currentColor" stroke-width="1.7"/>
          <path d="M12 11v5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>
          <circle cx="12" cy="7.75" r="1.05" fill="currentColor"/>
        </svg>
      </button>
    </div>

    <div v-if="showAbout" class="about-overlay" @click.self="showAbout = false">
      <div class="about-window">
        <div class="about-titlebar">
          <span class="about-title">關於</span>
          <button class="about-close" @click="showAbout = false" data-tip="關閉">&#x2715;</button>
        </div>
        <div class="about-body">
          <div class="about-card">
            <span class="about-card-label">程式版本</span>
            <div class="version-row">
              <span class="about-card-value">{{ appVersion ? `v${appVersion}` : "—" }}</span>
              <button
                class="btn-update"
                :class="{
                  ready: updateState === 'available',
                  progress: updateState === 'downloading' && updateProgress > 0,
                }"
                :style="{ '--pct': updateProgress + '%' }"
                :disabled="updateState === 'checking' || updateState === 'downloading'"
                @click="onUpdateClick"
              >
                {{ updateBtnText }}
              </button>
            </div>
          </div>
          <div class="about-card">
            <span class="about-card-label">相關連結</span>
            <button class="contact-row" @click="openUrl(DEV_SERVER_URL)">
              <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
                <path d="M20.3 4.9A19.8 19.8 0 0 0 15.4 3.4l-.24.5a18.3 18.3 0 0 1 4.34 1.35 16.4 16.4 0 0 0-5-1.58 18 18 0 0 0-3 0 16.4 16.4 0 0 0-5 1.58 18.3 18.3 0 0 1 4.34-1.35l-.24-.5A19.8 19.8 0 0 0 3.7 4.9C1.2 8.6.5 12.2.85 15.8a19.9 19.9 0 0 0 6.06 3.06l.73-1.13a13 13 0 0 1-2.05-.98l.5-.37a14.2 14.2 0 0 0 12.02 0l.5.37a13 13 0 0 1-2.05.98l.73 1.13a19.9 19.9 0 0 0 6.06-3.06c.42-4.17-.71-7.74-2.71-10.9ZM9.1 13.9c-.97 0-1.77-.9-1.77-2s.78-2 1.77-2 1.79.9 1.77 2c0 1.1-.79 2-1.77 2Zm5.8 0c-.97 0-1.77-.9-1.77-2s.78-2 1.77-2 1.79.9 1.77 2c0 1.1-.78 2-1.77 2Z"/>
              </svg>
              <span class="contact-text">
                <span class="contact-name">Discord</span>
              </span>
            </button>
            <button class="contact-row" @click="openUrl(GITHUB_URL)">
              <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
                <path d="M12 2C6.48 2 2 6.58 2 12.25c0 4.53 2.87 8.37 6.84 9.73.5.1.68-.22.68-.49v-1.7c-2.78.62-3.37-1.22-3.37-1.22-.46-1.18-1.11-1.5-1.11-1.5-.9-.63.07-.62.07-.62 1 .07 1.53 1.05 1.53 1.05.89 1.57 2.34 1.12 2.91.85.09-.66.35-1.12.63-1.37-2.22-.26-4.56-1.14-4.56-5.06 0-1.12.39-2.03 1.03-2.75-.1-.26-.45-1.3.1-2.7 0 0 .84-.28 2.75 1.05a9.34 9.34 0 0 1 5 0c1.91-1.33 2.75-1.05 2.75-1.05.55 1.4.2 2.44.1 2.7.64.72 1.03 1.63 1.03 2.75 0 3.93-2.34 4.8-4.57 5.05.36.32.68.94.68 1.9v2.82c0 .27.18.6.69.49A10.02 10.02 0 0 0 22 12.25C22 6.58 17.52 2 12 2Z"/>
              </svg>
              <span class="contact-text">
                <span class="contact-name">GitHub</span>
              </span>
            </button>
          </div>
          <div class="about-card">
            <span class="about-card-label">久世的程式</span>
            <button class="contact-row" @click="openUrl(KZ_MANA_URL)">
              <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
                <path d="M12 2C6.48 2 2 6.58 2 12.25c0 4.53 2.87 8.37 6.84 9.73.5.1.68-.22.68-.49v-1.7c-2.78.62-3.37-1.22-3.37-1.22-.46-1.18-1.11-1.5-1.11-1.5-.9-.63.07-.62.07-.62 1 .07 1.53 1.05 1.53 1.05.89 1.57 2.34 1.12 2.91.85.09-.66.35-1.12.63-1.37-2.22-.26-4.56-1.14-4.56-5.06 0-1.12.39-2.03 1.03-2.75-.1-.26-.45-1.3.1-2.7 0 0 .84-.28 2.75 1.05a9.34 9.34 0 0 1 5 0c1.91-1.33 2.75-1.05 2.75-1.05.55 1.4.2 2.44.1 2.7.64.72 1.03 1.63 1.03 2.75 0 3.93-2.34 4.8-4.57 5.05.36.32.68.94.68 1.9v2.82c0 .27.18.6.69.49A10.02 10.02 0 0 0 22 12.25C22 6.58 17.52 2 12 2Z"/>
              </svg>
              <span class="contact-text">
                <span class="contact-name">久世管理器</span>
              </span>
            </button>
          </div>
        </div>
      </div>
    </div>


  </div>
</template>

<style scoped>
/* Same sun/moon toggle as the kuze-site header (.mode), scaled to the 36px settings row */
.theme-btn {
  position: relative;
  flex: none;
  width: 36px;
  height: 36px;
  padding: 0;
  border-radius: 50%;
  /* --border 在這顆小圓上太淡，看不出是按鈕 */
  border: 1px solid color-mix(in srgb, var(--text) 22%, transparent);
  background: var(--surface);
  overflow: hidden;
  transition: transform 0.2s cubic-bezier(0.2, 0.7, 0.2, 1), box-shadow 0.2s cubic-bezier(0.2, 0.7, 0.2, 1);
}
.theme-btn:hover {
  transform: translateY(-1px);
  box-shadow: var(--card-shadow);
}
.theme-btn svg {
  position: absolute;
  left: 50%;
  top: 50%;
  width: 18px;
  height: 18px;
  margin: -9px;
  transition: transform 0.5s cubic-bezier(0.2, 0.7, 0.2, 1), opacity 0.3s;
}
.theme-btn .sun { color: color-mix(in srgb, var(--primary-color) 65%, var(--surface)); }
.theme-btn .moon { color: var(--primary-color); }
/* 開關都長一樣：換了配色整頁就變了，按鈕本身不另外標示（使用者拍板） */
.theme-btns { display: flex; gap: 10px; }
.theme-btn.fog { color: var(--primary-color); }
:root:not([data-theme="dark"]) .theme-btn .moon { opacity: 0; transform: rotate(-90deg) scale(0.4); }
:root[data-theme="dark"] .theme-btn .sun { opacity: 0; transform: rotate(90deg) scale(0.4); }

.settings-page {
  display: flex;
  flex-direction: column;
  flex: 1;
  overflow: hidden;
}

.scroll-area {
  flex: 1;
  overflow-y: auto;
  /* 跟主畫面 .scroll 同一個起點（上 16、左右 14），左右也對齊底部按鈕列 */
  padding: 16px 14px 12px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

/* ── 卡片 ── */
.card {
  background: var(--surface);
  border: var(--card-border);
  border-radius: 12px;
  overflow: hidden;
  box-shadow: var(--card-shadow);
  backdrop-filter: var(--card-filter);
  -webkit-backdrop-filter: var(--card-filter);
}

/* ── 行 ── */
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 15px 16px;
  min-height: 52px;
}
/* 連點解鎖時不要把標題反白選起來 */
.row-title.tappable {
  user-select: none;
}

.foldhead {
  cursor: pointer;
  user-select: none;
}
.foldend {
  display: flex;
  align-items: center;
  gap: 12px;
}
.foldchev {
  flex: none;
  color: var(--text3);
  transition: transform 0.15s;
}
.unfolded .foldchev {
  transform: rotate(180deg);
}

.row-title {
  font-size: 14px;
  font-weight: 400;
  color: var(--text);
}

/* 跟久世管理器設定頁同一組尺寸 */
.lg .row {
  min-height: 56px;
  padding: 10px 16px;
}
/* 展開後的內容列比標題列矮一點；標題列維持 56 */
.lg .foldhead ~ .row {
  min-height: 52px;
}

/* ── 膠囊開關 ── */
.pill-switch {
  flex: none;
  width: 34px;
  height: 19px;
  padding: 2px;
  border: none;
  border-radius: 999px;
  background: var(--trough);
  box-shadow: var(--trough-ring);
  cursor: pointer;
  display: flex;
  align-items: center;
  /* 全域 button 規則是 justify-content: center，會把圓點推到中間 */
  justify-content: flex-start;
  transition: background 0.18s ease;
}
.pill-switch:disabled {
  cursor: default;
  opacity: 0.45;
}
.pill-switch.on {
  background: var(--primary-color);
}
.pill-knob {
  width: 15px;
  height: 15px;
  border-radius: 50%;
  background: #fff;
  box-shadow: var(--switch-knob-shadow);
  transition: transform 0.18s ease;
}
.pill-switch.on .pill-knob {
  transform: translateX(15px);
}
.row-desc {
  font-size: 12px;
  color: var(--text3);
  line-height: 1.4;
}

/* 卡片的 backdrop-filter 各自成一層，後面的卡片會蓋住浮出來的清單，所以墊高一層 */
.card.unclipped {
  overflow: visible;
  position: relative;
  z-index: 2;
}

/* ── 下拉選單（遊戲解析度） ── */
.res-picker {
  position: relative;
}
.res-btn {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 124px;
  height: 30px;
  padding: 0 10px 0 12px;
  /* 跟上面的切換鈕同一種細框、沒有底色，擺在一起才是一家的 */
  background: transparent;
  border: 1px solid var(--border);
  border-radius: 8px;
  font-size: 13px;
  font-weight: 500;
  color: var(--text);
  transition: border-color 0.12s;
}
.res-btn svg {
  flex: none;
  color: var(--text3);
  transition: transform 0.15s;
}
.res-btn.on {
  border-color: var(--primary-border);
}
.res-btn.on svg {
  transform: rotate(180deg);
}
.res-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 10;
  min-width: 100%;
  list-style: none;
  padding: 4px;
  margin: 0;
  background: var(--ctx-menu-bg);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--ctx-shadow);
  backdrop-filter: blur(20px);
  -webkit-backdrop-filter: blur(20px);
}
.res-row {
  padding: 7px 10px;
  border-radius: 7px;
  font-size: 13px;
  color: var(--text2);
  white-space: nowrap;
  cursor: pointer;
}
.res-row:hover {
  background: var(--ctx-hover);
  color: var(--text);
}
.res-row.active {
  color: var(--primary-color);
  font-weight: 500;
}

.row-sep {
  height: 1px;
  background: var(--border2);
  margin: 0 8px;
}

/* ── 路徑輸入 ── */
.path-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px 14px 16px;
}

.path-input {
  flex: 1;
  min-width: 0;
  background: var(--input-bg);
  border: 1px solid var(--input-border);
  border-radius: 8px;
  padding: 9px 11px;
  font-size: 13px;
  color: var(--text2);
  outline: none;
  transition: border-color 0.15s, color 0.15s;
}
.path-input:focus {
  border-color: var(--primary-color);
  color: var(--text);
}
.path-input::placeholder { color: var(--text3); }

.btn-browse {
  flex-shrink: 0;
  background: var(--surface2);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 9px 14px;
  font-size: 13px;
  font-weight: 500;
  color: var(--text2);
  white-space: nowrap;
  transition: background 0.12s, color 0.12s;
}
.btn-browse:hover { background: var(--surface3); color: var(--text); }
.btn-browse.sm {
  height: 28px;
  /* 下面多 1px：中文字在行裡偏下，量過比框的正中間低 0.6px，墊一下往上推回去 */
  padding: 0 12px 1px;
  border-radius: 7px;
  font-size: 12px;
}
.btn-browse.sm.icon { width: 28px; padding: 0; }
.btn-browse:disabled { opacity: 0.45; cursor: default; }
.btn-browse:disabled:hover { background: var(--surface2); color: var(--text2); }
.row-btns { display: flex; gap: 6px; flex: none; }

/* ── 贊助愛心 ── */
.btn-heart {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 48px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  color: var(--text3);
  transition: background 0.15s, color 0.15s, transform 0.1s;
}
.btn-heart:hover {
  background: rgba(255,59,48,0.12);
  border-color: rgba(255,59,48,0.25);
  color: #ff3b30;
}
.btn-heart:active { transform: scale(0.94); }

.btn-info {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 48px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  color: var(--text3);
  transition: background 0.15s, color 0.15s, transform 0.1s;
}
.btn-info:hover { background: var(--glass-hover); color: var(--text); }
.btn-info:active { transform: scale(0.94); }

/* ── 關於（視窗內視窗） ── */
.about-overlay {
  position: absolute;
  inset: 0;
  z-index: 20;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.42);
  backdrop-filter: blur(2px);
  -webkit-backdrop-filter: blur(2px);
}

.about-window {
  width: 300px;
  max-width: calc(100% - 32px);
  background: var(--float);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.28);
  overflow: hidden;
}

.about-titlebar {
  display: flex;
  align-items: center;
  height: 38px;
  padding: 0 8px 0 14px;
  border-bottom: 1px solid var(--border2);
}
.about-title {
  flex: 1;
  font-size: 13px;
  font-weight: 600;
  color: var(--text2);
}
.about-close {
  width: 26px;
  height: 26px;
  display: flex;
  align-items: center;
  justify-content: center;
  border: none;
  background: none;
  color: var(--text3);
  border-radius: 6px;
  font-size: 12px;
  transition: background 0.12s, color 0.12s;
}
.about-close:hover { background: rgba(255,69,58,0.15); color: var(--red); }

.about-body {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 14px;
}

.about-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px;
  background: var(--surface2);
  border: 1px solid var(--border);
  border-radius: 10px;
}
.about-card-label {
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: var(--text3);
}
.about-card-value {
  font-size: 15px;
  font-weight: 600;
  color: var(--text);
}

.version-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.btn-update {
  flex-shrink: 0;
  padding: 5px 12px;
  font-size: 12px;
  font-weight: 500;
  color: var(--text2);
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 8px;
  white-space: nowrap;
  transition: background 0.12s, color 0.12s, border-color 0.12s;
}
.btn-update:hover:not(:disabled) { background: var(--glass-hover); color: var(--text); }
.btn-update:disabled { opacity: 0.55; }
.btn-update.ready {
  color: var(--on-primary);
  background: var(--primary-color);
  border-color: var(--primary-color);
}
/* 下載進度直接填在按鈕上，省一條額外的進度條 */
.btn-update.progress {
  color: var(--text);
  border-color: var(--primary-color);
  background: linear-gradient(
    to right,
    var(--primary-color) var(--pct),
    var(--surface) var(--pct)
  );
  opacity: 1;
  transition: none;
}

.contact-row {
  display: flex;
  align-items: center;
  justify-content: flex-start;
  gap: 10px;
  width: 100%;
  /* 沒有副標題了，只靠一行字撐高度會擠在一起，上下多留一點 */
  padding: 12px 8px;
  background: none;
  border: none;
  border-radius: 8px;
  color: var(--text2);
  text-align: left;
  transition: background 0.12s;
}
.contact-row:hover { background: var(--glass-hover); }
.contact-row svg { flex-shrink: 0; color: var(--text2); }
.contact-text { display: flex; flex-direction: column; gap: 1px; min-width: 0; }
.contact-name { font-size: 13px; font-weight: 500; color: var(--text); }

/* ── 底部按鈕 ── */
.bottom-bar {
  flex-shrink: 0;
  display: flex;
  gap: 7px;
  padding: 10px 14px 14px;
  border-top: 1px solid var(--border2);
  background: var(--bar);
}

.btn-save {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  padding: 12px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  font-size: 14px;
  font-weight: 500;
  color: var(--text2);
  transition: background 0.15s, color 0.15s;
}
.btn-save:hover { background: var(--surface2); color: var(--text); }
.btn-save.done {
  background: rgba(50,215,75,0.12);
  border-color: rgba(50,215,75,0.20);
  color: var(--green);
}
/* Apple-style squircle corners across the page (user's call). A squircle reads smaller than a circular
   arc of the same value, so each radius is about 1.7x. Circles and pills keep their shape; without
   support the radii above stay. */
@supports (corner-shape: squircle) {
  .card, .res-btn, .res-menu, .res-row, .path-input, .btn-browse, .btn-heart, .btn-info, .btn-save,
  .about-window, .about-close, .about-card, .btn-update, .contact-row,
  :deep(.pilltoggle), :deep(.pilltoggle .knob), :deep(.pilltoggle button) { corner-shape: squircle; }
  .card, .btn-heart, .btn-info, .btn-save { border-radius: 20px; }
  .about-window { border-radius: 24px; }
  .res-menu, .about-card { border-radius: 17px; }
  .res-btn, .path-input, .btn-browse, .btn-update, .contact-row, :deep(.pilltoggle) { border-radius: 14px; }
  .res-row, .btn-browse.sm { border-radius: 12px; }
  .about-close, :deep(.pilltoggle .knob), :deep(.pilltoggle button) { border-radius: 10px; }
}
</style>
