import { computed, ref } from "vue";

const THEME_KEY = "kusei:theme";
export type Theme = "neutral" | "dark";
// Light and dark each remember their own switch for the classic (pre-v3.3) palette
const CLASSIC_KEY: Record<Theme, string> = {
  neutral: "kusei:theme_classic_neutral",
  dark: "kusei:theme_classic_dark",
};

const current = ref<Theme>(
  (localStorage.getItem(THEME_KEY) as Theme) || "neutral"
);
const classicByTheme = ref<Record<Theme, boolean>>({
  neutral: localStorage.getItem(CLASSIC_KEY.neutral) === "1",
  dark: localStorage.getItem(CLASSIC_KEY.dark) === "1",
});
const classic = computed(() => classicByTheme.value[current.value]);

function apply() {
  const root = document.documentElement;
  if (current.value === "dark") root.setAttribute("data-theme", "dark");
  else root.removeAttribute("data-theme");
  if (classic.value) root.setAttribute("data-variant", "classic");
  else root.removeAttribute("data-variant");
}

apply();

export function useTheme() {
  function setTheme(t: Theme) {
    current.value = t;
    localStorage.setItem(THEME_KEY, t);
    apply();
  }
  function setClassic(on: boolean) {
    classicByTheme.value[current.value] = on;
    localStorage.setItem(CLASSIC_KEY[current.value], on ? "1" : "0");
    apply();
  }
  return { theme: current, setTheme, classic, setClassic };
}
