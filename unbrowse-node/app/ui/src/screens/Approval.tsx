import { useEffect, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import type { Pending } from "../core";
import { useAction, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Uni } from "../parts/Uni";
import { usd } from "../lib/money";

/**
 * US-016: an agent's payment over its key's threshold waits here, up to five minutes; no answer declines it. The
 * agent's request is held open in the core until this answers.
 */
export function ApprovalDialog({ open, onOpenChange, request }: { open: boolean; onOpenChange: (o: boolean) => void; request: Pending | undefined }) {
  const node = useNode();
  const act = useAction();
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(t);
  }, []);
  if (!request) return null;
  const left = Math.max(0, Math.round(request.expires_at - now));
  const mmss = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;

  async function decide(approve: boolean) {
    await act.run(approve ? "approve" : "decline", "decide", { id: request!.id, approve });
    node.approvals.reload();
    onOpenChange(false);
  }

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={request.amount_usd != null ? `${request.agent} wants to pay ${usd(request.amount_usd)}` : `${request.agent} wants to make a payment`}
      description={`On ${request.site}. Declines by itself in ${mmss}.`}
      media={<Uni mood="surprised" className="w-16 shrink-0" />}
      footer={
        <>
          <Button variant="secondary" pending={act.busy === "decline"} onClick={() => decide(false)}>Decline</Button>
          <Button pending={act.busy === "approve"} onClick={() => decide(true)}>Approve</Button>
        </>
      }
    >
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 type-label">
        <dt className="text-text-2">Route</dt>
        <dd className="text-text-1">{request.what}</dd>
        <dt className="text-text-2">Amount</dt>
        <dd className="text-text-1 data">
          {request.amount_usd != null ? `${usd(request.amount_usd)}, over the key's ${usd(request.threshold_usd)} threshold` : "The agent couldn't say; an unknown amount always asks"}
        </dd>
      </dl>
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}
