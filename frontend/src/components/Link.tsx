import { Link as RouterLink, type LinkProps as RouterLinkProps } from "react-router";

export interface LinkProps extends RouterLinkProps {
  variant?: "default" | "button";
}

/** In-app navigation link. For external URLs use ExternalLink. */
export function Link({ variant = "default", className, ...rest }: LinkProps) {
  const cls = [variant === "button" ? "btn btn-secondary" : "link", className ?? ""]
    .filter(Boolean)
    .join(" ");
  return <RouterLink {...rest} className={cls} />;
}

export interface ExternalLinkProps {
  href: string;
  children: React.ReactNode;
  className?: string;
}

/**
 * Link to a monitored site. Opens in a new tab with no opener and no
 * referrer, so the watched site never learns about the Lookout instance.
 */
export function ExternalLink({ href, children, className }: ExternalLinkProps) {
  let safe = false;
  try {
    const u = new URL(href);
    safe = u.protocol === "http:" || u.protocol === "https:";
  } catch {
    safe = false;
  }
  if (!safe) return <span className={className}>{children}</span>;
  return (
    <a href={href} target="_blank" rel="noopener noreferrer" className={className}>
      {children} <span className="visually-hidden">(opens in a new tab)</span>
    </a>
  );
}
