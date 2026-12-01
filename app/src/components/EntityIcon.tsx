import { useRef } from "react";
import { markBroken, useIcon } from "../icons";

/**
 * An app, game or folder's icon: the real icon on its own (no tile behind
 * it) when Roomy can find one, otherwise the first letter in the category's
 * colour, also without a box. Both fill the same square so names line up.
 */
export function EntityIcon({
  name,
  viz,
  iconKey,
  size = "md",
}: {
  name: string;
  viz: string;
  iconKey: string | null;
  size?: "md" | "lg";
}) {
  const ref = useRef<HTMLDivElement>(null);
  const src = useIcon(iconKey, ref);
  if (src && iconKey) {
    // Launcher art (JPEG) is a full square picture; it gets the picture's own rounded corners.
    const art = src.startsWith("data:image/jpeg");
    return (
      <div ref={ref} className={`avatar ${size} has-icon${art ? " art" : ""}`} aria-hidden>
        <img src={src} alt="" draggable={false} decoding="async" onError={() => markBroken(iconKey)} />
      </div>
    );
  }
  if (iconKey && src === undefined) {
    // Still loading: keep the space empty rather than flashing a letter first.
    return <div ref={ref} className={`avatar ${size} loading`} aria-hidden />;
  }
  const letter = (name.match(/[A-Za-z0-9]/)?.[0] ?? "?").toUpperCase();
  return (
    <div ref={ref} className={`avatar ${size} letter`} style={{ color: `var(--viz-${viz}-deep)` }} aria-hidden>
      {letter}
    </div>
  );
}
