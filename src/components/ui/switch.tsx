import * as React from "react"
import { Switch as SwitchPrimitive } from "radix-ui"

import { cn } from "@/lib/utils"

function Switch({
  className,
  size = "default",
  ...props
}: React.ComponentProps<typeof SwitchPrimitive.Root> & {
  size?: "sm" | "default"
}) {
  return (
    <SwitchPrimitive.Root
      data-slot="switch"
      data-size={size}
      className={cn(
        "peer group/switch inline-flex shrink-0 items-center rounded-full border border-transparent transition-colors outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50 data-[size=default]:h-[22px] data-[size=default]:w-10 data-[size=sm]:h-[18px] data-[size=sm]:w-8 data-[state=checked]:bg-primary data-[state=unchecked]:border-muted-foreground/70 data-[state=unchecked]:bg-transparent",
        className
      )}
      {...props}
    >
      <SwitchPrimitive.Thumb
        data-slot="switch-thumb"
        className={cn(
          "pointer-events-none block rounded-full ring-0 transition-[transform,background-color] duration-150 group-data-[size=default]/switch:size-[14px] group-data-[size=sm]/switch:size-[12px] data-[state=checked]:bg-primary-foreground data-[state=unchecked]:bg-muted-foreground data-[state=unchecked]:translate-x-[3px] group-data-[size=default]/switch:data-[state=checked]:translate-x-[21px] group-data-[size=sm]/switch:data-[state=checked]:translate-x-[15px]"
        )}
      />
    </SwitchPrimitive.Root>
  )
}

export { Switch }
