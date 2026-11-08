import { useState } from "react";
import type { AddFunds } from "../core";
import { useAction, useNode } from "../node";
import { Address } from "./Address";

/** Add funds, as Welcome and Money both start a top-up: the press, whether it is under way, and what came of it. */
export function useAddFunds() {
  const act = useAction();
  const [opened, setOpened] = useState<AddFunds | null>(null);
  const add = async () => {
    const r = await act.run("add", "add_funds");
    if (r !== undefined) setOpened(r);
  };
  return { add, pending: act.busy === "add", opened, error: act.error };
}

/** Where the top-up page went: opened in the browser, or its address when the node couldn't open it. */
export function TopUpOpened({ opened }: { opened: AddFunds | null }) {
  if (!opened) return null;
  return (
    <p className="type-body-sm text-text-2">
      {opened.opened ? "Opened in your browser." : <>Open <code className="type-code-sm break-all text-text-1">{opened.url}</code> to add funds.</>}
    </p>
  );
}

/** "Already have USDC?": where to send it, for someone who sends it themselves. The node moves it into its balance by itself. */
export function SendYourself() {
  const [shown, setShown] = useState(false);
  const me = useNode().identity.data?.address;
  return (
    <>
      <div>
        <button type="button" className="type-body-sm text-text-2 underline hover:text-text-1" onClick={() => setShown((v) => !v)}>Already have USDC?</button>
      </div>
      {shown && (
        <div className="flex flex-col gap-2 rounded-md bg-well p-3">
          <p className="type-body-sm text-text-2">Send USDC on Arc to</p>
          {me ? <Address address={me} label="node address" full /> : <code className="type-code-sm text-text-1">Reading the address…</code>}
        </div>
      )}
    </>
  );
}
