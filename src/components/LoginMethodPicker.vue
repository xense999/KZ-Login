<script setup lang="ts">
import type { LoginMethod } from "../stores/accounts";

defineProps<{ open: boolean; current: LoginMethod }>();
const emit = defineEmits<{ pick: [mode: LoginMethod]; close: [] }>();

const METHODS: { mode: LoginMethod; label: string }[] = [
  { mode: "qr", label: "QR Code" },
  { mode: "password", label: "帳號密碼" },
  { mode: "gamapass", label: "GamaPass" },
];
</script>

<template>
  <Transition name="picker" :duration="{ enter: 500, leave: 250 }">
    <div v-if="open" class="picker">
      <div class="scrim" @click="emit('close')"></div>
      <div class="panel" role="menu" aria-label="選擇登入方式">
        <button
          v-for="m in METHODS"
          :key="m.mode"
          type="button"
          role="menuitemradio"
          class="tile"
          :class="{ on: m.mode === current }"
          :aria-checked="m.mode === current"
          @click="emit('pick', m.mode)"
        >
          <svg v-if="m.mode === 'qr'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <rect x="3.5" y="3.5" width="6.5" height="6.5" rx="1.5" /><rect x="14" y="3.5" width="6.5" height="6.5" rx="1.5" />
            <rect x="3.5" y="14" width="6.5" height="6.5" rx="1.5" /><path d="M14 14h2.5v2.5H14zM18.5 18.5h2M14 20.5h2.5M20.5 14v2.5" />
          </svg>
          <svg v-else-if="m.mode === 'password'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <rect x="4.5" y="10.5" width="15" height="10" rx="2.5" /><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5" />
            <circle cx="12" cy="15.5" r="1.3" fill="currentColor" stroke="none" />
          </svg>
          <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 3.5 19 6v5.5c0 4.3-3 7.6-7 9-4-1.4-7-4.7-7-9V6z" /><path d="m9 12 2 2 4-4" />
          </svg>
          {{ m.label }}
        </button>
      </div>
    </div>
  </Transition>
</template>

<style scoped>
/* Sits inside .page-container, so the title bar above stays sharp while the page dims. */
.picker { position: absolute; inset: 0; z-index: 20; }

.scrim {
  position: absolute; inset: 0;
  background: rgb(10 15 25 / 0.22);
  backdrop-filter: blur(6px);
}

/* Panel uses the bottom bar's colour; tiles reuse .btn-ghost (others) and .btn-solid (current). */
.panel {
  position: absolute; left: 8px; right: 8px; top: 8px;
  display: flex; gap: 8px; padding: 12px;
  background: var(--bar);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: var(--ctx-shadow);
}

.tile {
  flex: 1;
  display: flex; flex-direction: column; align-items: center; gap: 6px;
  padding: 14px 4px 10px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 12px;
  font-size: 11.5px; font-weight: 500; color: var(--text2);
  white-space: nowrap;
  transition: background 0.15s, color 0.15s;
}
.tile:hover { background: var(--surface2); color: var(--text); }
.tile svg { width: 24px; height: 24px; }
.tile.on {
  background: color-mix(in srgb, var(--primary-bg) 50%, transparent);
  border-color: color-mix(in srgb, var(--primary-border) 65%, transparent);
  font-weight: 600; color: var(--primary-color);
}
.tile.on:hover { background: var(--primary-bg); }

/* Apple-style continuous corners; the radius is larger because a squircle reads smaller than
   a circular arc of the same value. Without support the plain 12/14px above stays. */
@supports (corner-shape: squircle) {
  .panel { corner-shape: squircle; border-radius: 34px; }
  .tile { corner-shape: squircle; border-radius: 28px; }
}

.picker-enter-active .scrim, .picker-leave-active .scrim { transition: opacity 0.25s; }
.picker-enter-active .panel { transition: transform 0.5s cubic-bezier(0.32, 1.28, 0.5, 1), opacity 0.2s; }
.picker-leave-active .panel { transition: transform 0.25s ease-in, opacity 0.2s; }
.picker-enter-from .scrim, .picker-leave-to .scrim { opacity: 0; }
.picker-enter-from .panel, .picker-leave-to .panel { transform: translateY(-120%); opacity: 0; }
</style>
