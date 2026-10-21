import { useEffect, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Dialog } from "../parts/Dialog";
import { Uni } from "../parts/Uni";
import { usd } from "../lib/money";
import type { approval as Sample } from "../sample";

/**
 * US-016: a payment over the key's threshold waits here, up to five minutes; no answer declines it. Confirming takes
 * the device's passkey or Touch ID, which the core asks for; the window never holds the key.
 */
export function ApprovalDialog({ open, onOpenChange, request, onDecide }: { open: boolean; onOpenChange: (o: boolean) => void; request: typeof Sample; onDecide: (approved: boolean) => void }) {
  const [left, setLeft] = useState(request.expiresInSec);
  useEffect(() => {
    const t = setInterval(() => setLeft((s) => Math.max(0, s - 1)), 1000);
    return () => clearInterval(t);
  }, []);
  useEffect(() => {
    if (left === 0) onDecide(false);
  }, [left, onDecide]);
  const mmss = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={`${request.agent} wants to pay ${usd(request.amountUsd)}`}
      description={`On ${request.site}. Declines by itself in ${mmss}.`}
      media={<Uni mood="surprised" className="w-16 shrink-0" />}
      footer={
        <>
          <Button variant="secondary" onClick={() => onDecide(false)}>Decline</Button>
          <Button onClick={() => onDecide(true)}>Approve with Touch ID</Button>
        </>
      }
    >
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 type-label">
        <dt className="text-text-2">Action</dt>
        <dd className="text-text-1">{request.action}</dd>
        <dt className="text-text-2">Amount</dt>
        <dd className="text-text-1 data">{usd(request.amountUsd)}, over the key's {usd(request.thresholdUsd)} threshold</dd>
        <dt className="text-text-2">Cap on this site</dt>
        <dd className="text-text-1 data">{usd(request.capUsd)} a booking</dd>
        <dt className="text-text-2">How you'll know</dt>
        <dd className="text-text-1">{request.readBack}</dd>
      </dl>
    </Dialog>
  );
}
