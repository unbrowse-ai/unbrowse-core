// Sample figures from the PRD mockups (Figures 1 and 3). Nothing here is real yet; the top bar says so.
import type { StatusValue } from "@/components/quartz/ui/status";

export const earnings = Array.from({ length: 30 }, (_, i) => ({
  day: `Day ${i + 1}`,
  earned: Math.round(95 + i * 3.4 + Math.sin(i / 2) * 14),
}));

export const learned: { site: string; what: string; method: string; path: string; status: StatusValue; word: string }[] = [
  { site: "airbnb.com", what: "Search stays by city and dates", method: "GET", path: "/api/v3/StaysSearch", status: "ok", word: "Published" },
  { site: "linkedin.com", what: "Send a message", method: "POST", path: "/voyager/api/messaging", status: "waiting", word: "Needs bond" },
  { site: "skyscanner.net", what: "Flight prices", method: "GET", path: "/g/conductor/v1/fps3/search", status: "ok", word: "Repaired, now best" },
  { site: "github.com", what: "Find issues", method: "GET", path: "/search/issues", status: "idle", word: "Duplicate" },
];

export const agentKeys = [
  { name: "Claude Code on laptop", address: "0x7a1c2b9e4f0d3a8c6b5e1d2f9a0c4b7e3d8fe93f", cap: "$5.00", spent: "$1.24", approval: "Payments over $25", expires: "12 Nov" },
  { name: "Research agent in cloud", address: "0x19be4a7c2d8f0e3b6a1c9d5f2e8b0a4c7d3e02aa", cap: "$2.00", spent: "$0.31", approval: "No payments allowed", expires: "22 Oct" },
  { name: "Shopping assistant on phone", address: "0xc04d8e2a6b1f9c3d7e0a5b2c8f4d1e6a9b3c71b0", cap: "$1.00", spent: "$0.00", approval: "Payments over $25", expires: "1 Nov" },
];
