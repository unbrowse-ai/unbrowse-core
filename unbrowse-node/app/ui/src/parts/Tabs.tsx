// Stand-in for Quartz's Tabs (not installed): underline tabs on one full-width rule, the 2px indicator as wide as the
// label, each tab with its count. Base UI does the keyboard and the roles.
import { Tabs as T } from "@base-ui/react/tabs";
import { cn } from "@/lib/quartz/utils";

export function Tabs<V extends string>({ value, onValueChange, items, label }: {
  value: V;
  onValueChange: (v: V) => void;
  items: { value: V; label: string; count?: number }[];
  label: string;
}) {
  return (
    <T.Root value={value} onValueChange={(v) => onValueChange(v as V)}>
      <T.List aria-label={label} className="flex gap-5 overflow-x-auto border-b border-hair">
        {items.map((it) => (
          <T.Tab
            key={it.value}
            value={it.value}
            className={cn(
              "-mb-px flex h-(--control-lg) shrink-0 items-center gap-1.5 border-b-2 border-transparent type-label text-text-2 outline-none",
              "hover:text-text-1 focus-visible:focus-ring data-active:border-ink data-active:text-text-1",
            )}
          >
            {it.label}
            {it.count != null && <span className="type-label-sm text-text-3 data">{it.count}</span>}
          </T.Tab>
        ))}
      </T.List>
    </T.Root>
  );
}
