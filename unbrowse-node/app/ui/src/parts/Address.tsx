import { CopyButton } from "@/components/quartz/ui/copy-button";
import { shortHex } from "../lib/format";

/** An address in mono with its copy button: the whole address is copied, however much of it fits. `full` shows all of
 *  it, wrapping; otherwise it is shortened. Renders nothing until the address is known. */
export function Address({ address, label, full = false }: { address: string | null | undefined; label: string; full?: boolean }) {
  if (!address) return null;
  return (
    <span className="inline-flex min-w-0 items-center gap-1">
      <code className={full ? "type-code-sm break-all text-text-1" : "truncate type-code-sm text-text-1"} title={address}>
        {full ? address : shortHex(address)}
      </code>
      <CopyButton value={address} label={label} />
    </span>
  );
}
