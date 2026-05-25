import { providerColor } from "../theme";

export function ProviderDot({
  provider,
  size = 8,
}: {
  provider: string;
  size?: number;
}) {
  return (
    <span
      style={{
        width: size,
        height: size,
        borderRadius: "50%",
        background: providerColor(provider),
        flexShrink: 0,
        display: "inline-block",
      }}
    />
  );
}
