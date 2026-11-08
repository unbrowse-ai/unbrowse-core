import { useEffect, useState } from "react";

/** The window's screens, in the order the side bar lists them: each is reached at `#<id>`. */
export const areas = [
  { id: "node", label: "Node" },
  { id: "browser", label: "Browser" },
  { id: "routes", label: "My routes" },
  { id: "money", label: "Money" },
  { id: "vault", label: "Vault" },
  { id: "access", label: "Agent access" },
  { id: "activity", label: "Activity" },
  { id: "board", label: "Leaderboard" },
  { id: "settings", label: "Settings" },
] as const;

export type AreaId = (typeof areas)[number]["id"];

/** Goes to a screen: every screen's way to another, so the address bar is written in one place. */
export type Go = (a: AreaId) => void;

/** The screen the address names, and the way to another. */
export function useArea(): [AreaId | "welcome", Go] {
  const read = () => {
    // #wallet is the Money screen's name from before, kept for links to it.
    const id = window.location.hash.slice(1) === "wallet" ? "money" : window.location.hash.slice(1);
    if (id === "welcome") return "welcome" as const;
    return (areas.some((a) => a.id === id) ? id : "node") as AreaId;
  };
  const [area, setArea] = useState(read);
  useEffect(() => {
    const onChange = () => setArea(read());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return [area, (a) => (window.location.hash = a)];
}
