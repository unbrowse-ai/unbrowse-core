// Stand-in for Quartz's Dialog, which its registry could not install here: Base UI's dialog in Quartz's overlay
// surface and backdrop, with the grey shell, the white body and the actions on the grey, as the Dialog page describes.
import { Dialog as D } from "@base-ui/react/dialog";
import type { ReactNode } from "react";
import { cn } from "@/lib/quartz/utils";
import { backdropClass, overlayMotion, overlayShellSurface } from "@/lib/quartz/overlay";
import { useQuartzPortal } from "@/lib/quartz/portal";

export function Dialog({ open, onOpenChange, title, description, children, footer, media, className }: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  footer?: ReactNode;
  media?: ReactNode;
  className?: string;
}) {
  const container = useQuartzPortal();
  return (
    <D.Root open={open} onOpenChange={onOpenChange}>
      <D.Portal container={container}>
        <D.Backdrop className={backdropClass} />
        <D.Popup className={cn(overlayShellSurface, overlayMotion, "fixed top-1/2 left-1/2 z-(--z-overlay) flex max-h-[calc(100dvh-var(--space-8))] w-[calc(100vw-var(--space-8))] max-w-overlay -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden", className)}>
          <div className="m-1 flex flex-col gap-4 overflow-y-auto rounded-[calc(var(--radius-frame)-4px)] bg-page p-5 frame">
            <div className="flex items-start gap-4">
              <div className="flex min-w-0 flex-1 flex-col gap-1">
                <D.Title className="type-heading-sm tracking-heading text-text-1">{title}</D.Title>
                {description && <D.Description className="type-body text-text-2">{description}</D.Description>}
              </div>
              {media}
            </div>
            {children}
          </div>
          {footer && <div className="flex flex-wrap items-center justify-end gap-2 px-4 py-3">{footer}</div>}
        </D.Popup>
      </D.Portal>
    </D.Root>
  );
}

export const DialogClose = D.Close;
