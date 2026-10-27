import { cn } from "@/lib/quartz/utils";
import { mark, uni, type Mood } from "./art";

/** Uni, in one of the film's moods. Decorative unless given a label: the status beside it carries the meaning. */
export function Uni({ mood = "neutral", label, className }: { mood?: Mood; label?: string; className?: string }) {
  return <img src={uni[mood]} alt={label ?? ""} aria-hidden={label ? undefined : true} draggable={false} className={cn("h-auto select-none", className)} />;
}

export function Mark({ className }: { className?: string }) {
  return <img src={mark} alt="" aria-hidden draggable={false} className={cn("h-auto select-none", className)} />;
}
