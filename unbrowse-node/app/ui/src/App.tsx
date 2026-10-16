import { useEffect, useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Breadcrumb, BreadcrumbItem, BreadcrumbList, BreadcrumbPage, BreadcrumbSeparator } from "@/components/quartz/ui/breadcrumb";
import { Status } from "@/components/quartz/ui/status";
import { cn } from "@/lib/quartz/utils";
import { Overview } from "./screens/Overview";
import { Wallet } from "./screens/Wallet";
import { NotBuilt } from "./screens/NotBuilt";

const areas = [
  { id: "overview", label: "Overview" },
  { id: "routes", label: "Routes" },
  { id: "wallet", label: "Wallet" },
  { id: "vault", label: "Vault" },
  { id: "access", label: "Agent access" },
  { id: "activity", label: "Activity" },
  { id: "settings", label: "Settings" },
] as const;

type AreaId = (typeof areas)[number]["id"];

function useArea(): AreaId {
  const read = () => {
    const id = window.location.hash.slice(1);
    return (areas.some((a) => a.id === id) ? id : "overview") as AreaId;
  };
  const [area, setArea] = useState<AreaId>(read);
  useEffect(() => {
    const onChange = () => setArea(read());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return area;
}

export function App() {
  const area = useArea();
  const current = areas.find((a) => a.id === area)!;

  return (
    <div className="flex min-h-dvh">
      {/* Quartz has no sidebar component yet, so this nav is composed from its tokens. */}
      <aside className="sticky top-0 flex h-dvh w-(--sidebar) shrink-0 flex-col gap-6 border-e border-hair bg-page px-3 py-4">
        <div className="px-2 type-heading-sm text-text-1">Unbrowse</div>
        <nav aria-label="Areas" className="flex flex-col gap-0.5">
          {areas.map((a) => (
            <a
              key={a.id}
              href={`#${a.id}`}
              aria-current={a.id === area ? "page" : undefined}
              className={cn(
                "flex h-(--control) items-center rounded-md px-2 type-label text-text-2 hover:bg-hover",
                a.id === area && "bg-selected text-text-1",
              )}
            >
              {a.label}
            </a>
          ))}
        </nav>
        <div className="mt-auto flex flex-col gap-1 px-2">
          <Status status="ok">Home node online</Status>
          <span className="type-code-sm text-text-3">this-mac</span>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="sticky top-0 z-10 flex h-(--topbar) shrink-0 items-center gap-2 bg-page px-(--gutter-sm) sm:px-(--gutter)">
          <Breadcrumb>
            <BreadcrumbList>
              <BreadcrumbItem>This node</BreadcrumbItem>
              <BreadcrumbSeparator />
              <BreadcrumbItem>
                <BreadcrumbPage>{current.label}</BreadcrumbPage>
              </BreadcrumbItem>
            </BreadcrumbList>
          </Breadcrumb>
          <Badge className="ms-auto">Sample data</Badge>
        </header>
        <main className="mx-auto flex w-full max-w-(--container) flex-col gap-6 px-(--gutter-sm) py-6 sm:px-(--gutter)">
          {area === "overview" && <Overview />}
          {area === "wallet" && <Wallet />}
          {area !== "overview" && area !== "wallet" && <NotBuilt title={current.label} />}
        </main>
      </div>
    </div>
  );
}
