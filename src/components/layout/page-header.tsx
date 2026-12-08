import type { ReactNode } from "react";

interface Props {
  title: string;
  subtitle: string;
  actions?: React.ReactNode;
}

export function PageHeader({ title, subtitle, actions }: Props) {
  return (
    <div className="mb-4 space-y-1">
      <h1 className="text-xl font-semibold tracking-tight sm:text-[22px]">{title}</h1>
      <p className="max-w-3xl text-sm leading-relaxed text-muted-foreground">{subtitle}</p>
      {actions ? <div className="mt-2 flex items-center gap-2">{actions}</div> : null}
    </div>
  );
}
