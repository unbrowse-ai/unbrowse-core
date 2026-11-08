// Stand-in for Quartz's Input and Field (not installed): the label above, a paper control with the control line,
// one height, the hint under it in text-2.
import { useId, type ReactNode } from "react";
import { cn } from "@/lib/quartz/utils";

export function Field({ label, hint, suffix, className, ...props }: { label: ReactNode; hint?: ReactNode; suffix?: ReactNode } & React.ComponentProps<"input">) {
  const id = useId();
  return (
    <div className={cn("flex flex-col gap-2", className)}>
      <label htmlFor={id} className="type-label font-medium text-text-1">{label}</label>
      <div className="flex h-(--control) items-center rounded-md bg-page px-3 shadow-[inset_0_0_0_1px_var(--line-control)] focus-within:focus-ring">
        <input id={id} className="min-w-0 flex-1 bg-transparent type-label text-text-1 outline-none placeholder:text-text-3 data" {...props} />
        {suffix && <span className="ms-2 shrink-0 type-label text-text-3">{suffix}</span>}
      </div>
      {hint && <p className="type-body-sm text-text-2">{hint}</p>}
    </div>
  );
}
