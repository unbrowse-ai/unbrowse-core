import type { ReactNode } from "react";

/** What the owner never needs to touch, folded away (spec §75.1): the node's key and address, its identity, agent keys,
 *  the recovery phrase and the stake's controls. Closed until the owner opens it. */
export function Advanced({ children }: { children: ReactNode }) {
  return (
    <details className="group flex flex-col gap-4 border-t border-hair pt-4">
      <summary className="flex cursor-pointer list-none items-center gap-2 type-label text-text-2 select-none hover:text-text-1">
        <span aria-hidden className="inline-block transition-transform group-open:rotate-90">›</span>
        Advanced
      </summary>
      <div className="mt-4 flex flex-col gap-4">{children}</div>
    </details>
  );
}
