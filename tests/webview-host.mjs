import { execFileSync, spawn } from "node:child_process";
import { basename } from "node:path";

// WebView2 150+ ignores WEBVIEW2_* overrides in elevated hosts. GitHub's
// hosted Windows jobs run elevated, so give only this benchmark executable
// its arguments via the supported machine policy on the disposable runner.
// https://github.com/MicrosoftEdge/WebView2Feedback/issues/5645
export function spawnWebViewHost(executable, args, options) {
  const env = { ...options.env };
  delete env.WEBVIEW2_USER_DATA_FOLDER;
  const launch = () => spawn(executable, args, { ...options, env });
  if (process.env.GITHUB_ACTIONS !== "true" || process.env.RUNNER_ENVIRONMENT !== "github-hosted") {
    return launch();
  }

  const key = String.raw`HKLM\SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments`;
  const name = basename(executable);
  const policy = (command, ...extra) => execFileSync("reg.exe", [command, key, "/v", name, ...extra], {
    windowsHide: true, stdio: ["ignore", "pipe", "inherit"],
  });
  // No /f on add. Refuse to replace an existing value.
  policy("add", "/t", "REG_SZ", "/d", env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS);
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  console.log("Configured WebView2 benchmark arguments for", name);
  const cleanup = () => {
    process.off("exit", cleanup);
    policy("delete", "/f");
  };
  process.once("exit", cleanup);
  try {
    const child = launch();
    child.once("exit", cleanup);
    child.once("error", () => { if (!child.pid) cleanup(); });
    return child;
  } catch (error) {
    cleanup();
    throw error;
  }
}
