/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** "true" in `tauri dev` and `tauri build --debug`, "false" in release builds, unset outside Tauri. */
  readonly TAURI_ENV_DEBUG?: string;
}
