import { useQuery } from "@tanstack/react-query";
import { api, type Provider } from "../api/tauri";
import { Chip } from "../components/Button";
import { C } from "../theme";
import { useUi } from "../state/store";

const DAYS_WINDOWS = [7, 30, 0] as const;

export function FilterBar() {
  const providerFilter = useUi((s) => s.providerFilter);
  const daysWindow = useUi((s) => s.daysWindow);
  const setProvider = useUi((s) => s.setProviderFilter);
  const setDays = useUi((s) => s.setDaysWindow);

  const providers = useQuery({
    queryKey: ["providers"],
    queryFn: () => api.listProviders(),
  });

  return (
    <div style={{ display: "flex", gap: 4 }}>
      <Chip
        active={providerFilter === null}
        onClick={() => setProvider(null)}
        style={{ width: 80 }}
      >
        all
        {providers.data && (
          <span style={chipCount}>
            {providers.data.reduce((a, b) => a + b.session_count, 0)}
          </span>
        )}
      </Chip>
      {providers.data?.map((p) => (
        <Chip
          key={p.provider}
          active={providerFilter === p.provider}
          onClick={() => setProvider(p.provider as Provider)}
          title={
            p.cleanup_period_days
              ? `cleanup: ${p.cleanup_period_days}d`
              : undefined
          }
          style={{ width: 80 }}
        >
          {p.provider}
          <span style={chipCount}>{p.session_count}</span>
        </Chip>
      ))}
      <span style={{ flex: 1 }} />
      {DAYS_WINDOWS.map((d) => (
        <Chip
          key={d}
          active={daysWindow === d}
          onClick={() => setDays(d)}
          style={{ width: 36 }}
        >
          {d === 0 ? "all" : `${d}d`}
        </Chip>
      ))}
    </div>
  );
}

const chipCount: React.CSSProperties = {
  background: C.bg,
  borderRadius: 8,
  padding: "0 5px",
  fontSize: 10,
  color: C.textDim,
};
