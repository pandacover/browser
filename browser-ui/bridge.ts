export type SettingsSnapshot = {
  type: "browserSettings";
  update: {
    status: "idle" | "checking" | "available" | "downloading" | "ready" | "installing";
    current: string;
    next: string | null;
    percent: number;
    checked: boolean;
    canInstall: boolean;
    unavailable: string;
    notes: string | null;
    error: string | null;
  };
  performance: {
    dataSaver: boolean;
    blockAds: boolean;
    blockTrackers: boolean;
    preventAutoplay: boolean;
    deferMedia: boolean;
    prioritizeForeground: boolean;
    adaptiveResources: boolean;
    progressiveReads: boolean;
    lightweightFetch: boolean;
    prewarm: boolean;
    exceptions: string[];
  };
  performanceError: string | null;
  sidebarDocked: boolean;
  interfaceFontScale: number;
  importBusy: boolean;
  arcStatus: string;
  passwordStatus: string;
  spaceName: string;
  storageIssue: string;
  storageError: string | null;
};

type SettingsCommand =
  | { cmd: "setPerformance"; key: Exclude<keyof SettingsSnapshot["performance"], "exceptions">; enabled: boolean }
  | { cmd: "setPerformance"; key: "exception"; host: string; enabled: boolean }
  | { cmd: "setInterfaceFont"; scale: number }
  | {
      cmd: "ready" | "toggleSidebar" | "checkUpdate" | "downloadUpdate" | "restartForUpdate"
        | "openAppearance" | "importInstalledArc" | "chooseArcFile" | "chooseArcFolder" | "choosePasswords" | "managePasswords";
    };

type MessageListener = (event: MessageEvent<unknown>) => void;
type Ipc = { postMessage(message: string): void };
type WebView = Ipc & {
  addEventListener(type: "message", listener: MessageListener): void;
  removeEventListener(type: "message", listener: MessageListener): void;
};

declare global {
  interface Window {
    chrome?: { webview?: WebView };
    ipc?: Ipc;
    __browserReceive?: (message: unknown) => void;
  }
}

export function send(command: SettingsCommand) {
  (window.chrome?.webview ?? window.ipc)?.postMessage(JSON.stringify(command));
}

export function connect(onSnapshot: (snapshot: SettingsSnapshot) => void) {
  const webview = window.chrome?.webview;
  const receive = (message: unknown) => {
    // The native host serializes this payload. Ignore messages for other surfaces.
    if (message && typeof message === "object" && "type" in message && message.type === "browserSettings") {
      onSnapshot(message as SettingsSnapshot);
    }
  };
  const onMessage: MessageListener = (event) => receive(event.data);
  webview?.addEventListener("message", onMessage);
  window.__browserReceive = receive;
  send({ cmd: "ready" });
  return () => {
    webview?.removeEventListener("message", onMessage);
    if (window.__browserReceive === receive) delete window.__browserReceive;
  };
}

/** Listen on both native hosts. A tab's macOS host delivers JSON through __browserReceive. */
export function connectSurface<Message = Record<string, unknown>>(receive: (message: Message) => void) {
  const host = window.chrome?.webview;
  const previous = window.__browserReceive;
  const decode = (message: unknown) => {
    if (typeof message === "string") {
      try { message = JSON.parse(message); } catch { return; }
    }
    if (message && typeof message === "object") receive(message as Message);
  };
  const listener: MessageListener = (event) => decode(event.data);
  host?.addEventListener("message", listener);
  if (!host) window.__browserReceive = decode;
  return () => {
    host?.removeEventListener?.("message", listener);
    if (window.__browserReceive === decode) window.__browserReceive = previous;
  };
}

export function post(command: { cmd: string; [key: string]: unknown }) {
  (window.chrome?.webview ?? window.ipc)?.postMessage(JSON.stringify(command));
}

export type Appearance = {
  points: { color: string; x: number; y: number }[];
  intensity: number;
  grain: number;
  wallpaper: string;
  x: number;
  y: number;
  zoom: number;
  dim: number;
  blur: number;
  material: "solid" | "frosted" | "glass";
  opacity: { sidebar: number; toolbar: number; tabs: number; agent: number };
};

export type ThemePreset = { id: string; name: string; appearance: Appearance };

export type AppearanceSession = {
  type: "open";
  mode: "appearance";
  token: number;
  space: { id: number; name: string; color: string };
  colors: string[];
  appearance: Appearance | null;
  presets: ThemePreset[];
  assets: Record<string, string>;
};

type AppearanceCommand =
  | { cmd: "previewAppearance" | "applyAppearance"; appearance: Appearance | null }
  | { cmd: "choosingWallpaper"; active: boolean }
  | { cmd: "importWallpaper"; id: string; data: string }
  | { cmd: "loadWallpaper"; id: string }
  | ({ cmd: "savePreset" } & ThemePreset)
  | { cmd: "deletePreset"; id: string }
  | { cmd: "close" };

export function editAppearance(token: number, command: AppearanceCommand) {
  post({ ...command, token });
}
