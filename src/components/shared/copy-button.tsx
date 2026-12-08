import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { Check, Copy } from "lucide-react";
import { buttonVariants } from "@/components/ui/button";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

interface Props {
  value: string;
  label?: string;
}

export function CopyButton({ value, label = "Copy" }: Props) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; window.clearTimeout(timer.current); };
  }, []);

  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      if (!mounted.current) return;
      setCopied(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), 1500);
    } catch {
      if (mounted.current) toast.error("Could not copy to clipboard. Try selecting and copying the text manually.");
    }
  }

  return (
    <TooltipProvider>
      <Tooltip>
        {/* Native <button> + buttonVariants: Radix asChild needs a ref, which
            React 18 only delivers to host elements. */}
        <TooltipTrigger asChild>
          <button
            type="button"
            aria-label={label}
            onClick={() => void copy()}
            className={cn(buttonVariants({ variant: "ghost", size: "icon" }))}
          >
            {copied ? <Check aria-hidden="true" className="text-success" /> : <Copy aria-hidden="true" />}
          </button>
        </TooltipTrigger>
        <TooltipContent>{copied ? "Copied" : label}</TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}
