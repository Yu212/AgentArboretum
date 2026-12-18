import { createPortal } from "react-dom";
import { useEffect, useState } from "react";
import { C, MONO } from "../../theme";

export function TranscriptImage({
  src,
  alt,
  maxWidth,
  maxHeight,
}: {
  src: string;
  alt: string;
  maxWidth: number | string;
  maxHeight: number;
}) {
  const [expanded, setExpanded] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => setFailed(false), [src]);
  useEffect(() => {
    if (!expanded) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setExpanded(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [expanded]);

  if (failed) {
    return <ImageUnavailable source={alt || src} />;
  }

  const image = (
    <img
      src={src}
      alt={alt}
      loading="lazy"
      onError={() => setFailed(true)}
      style={{
        display: "block",
        maxWidth,
        maxHeight,
        width: "auto",
        height: "auto",
        objectFit: "contain",
        background: C.bgInput,
        border: `1px solid ${C.border}`,
        borderRadius: 4,
        cursor: "zoom-in",
      }}
      onClick={(event) => {
        event.stopPropagation();
        setExpanded(true);
      }}
    />
  );

  return (
    <>
      {image}
      {expanded &&
        createPortal(
          <div
            role="dialog"
            aria-modal="true"
            aria-label={alt || "Expanded transcript image"}
            onClick={() => setExpanded(false)}
            style={{
              position: "fixed",
              inset: 0,
              zIndex: 10000,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              padding: 24,
              background: "rgba(0, 0, 0, 0.88)",
              cursor: "zoom-out",
            }}
          >
            <img
              src={src}
              alt={alt}
              onClick={(event) => event.stopPropagation()}
              style={{
                display: "block",
                maxWidth: "calc(100vw - 48px)",
                maxHeight: "calc(100vh - 48px)",
                objectFit: "contain",
                cursor: "default",
              }}
            />
          </div>,
          document.body,
        )}
    </>
  );
}

export function ImageUnavailable({ source }: { source: string }) {
  return (
    <div
      title={source}
      style={{
        margin: "4px 0",
        padding: "7px 9px",
        border: `1px solid ${C.border}`,
        background: C.bgInput,
        color: C.textDim,
        fontFamily: MONO,
        fontSize: 10,
        lineHeight: 1.4,
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
      }}
    >
      image unavailable · {source}
    </div>
  );
}
