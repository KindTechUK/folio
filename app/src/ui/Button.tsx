import type { ButtonHTMLAttributes } from "react";

// Button primitive; looks live in theme.css (`.btn`, `.btn--<variant>`, `.btn--<size>`).

type Variant = "primary" | "secondary" | "ghost" | "danger";
type Size = "xs" | "sm" | "md";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: Variant;
  size?: Size;
}

export default function Button({
  variant = "secondary",
  size = "md",
  className,
  ...rest
}: ButtonProps) {
  const classes = ["btn", `btn--${variant}`, `btn--${size}`];
  if (className) classes.push(className);
  return <button className={classes.join(" ")} {...rest} />;
}
