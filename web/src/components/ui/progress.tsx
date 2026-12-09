import { Progress as ProgressPrimitive } from "@base-ui/react/progress";

import { cn } from "#/lib/utils.ts";

function Progress({ className, ...props }: ProgressPrimitive.Root.Props) {
	return (
		// Full width on the root too: in a flex row it would otherwise shrink to 0.
		<ProgressPrimitive.Root data-slot="progress" className="w-full" {...props}>
			<ProgressPrimitive.Track
				data-slot="progress-track"
				className={cn(
					"block h-2 overflow-hidden rounded-full bg-secondary",
					className,
				)}
			>
				<ProgressPrimitive.Indicator
					data-slot="progress-indicator"
					className="block h-full bg-primary transition-[width]"
				/>
			</ProgressPrimitive.Track>
		</ProgressPrimitive.Root>
	);
}

export { Progress };
