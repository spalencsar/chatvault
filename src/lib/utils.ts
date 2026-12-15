import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import pkg from "../../package.json";

export { cn } from "cn";

/** Returns the live Tauri app version, initialized from package.json. */
export function useAppVersion(): string {
  const [version, setVersion] = useState(pkg.version);
  useEffect(() => {
    getVersion().then(setVersion).catch(() => {});
  }, []);
  return version;
}
