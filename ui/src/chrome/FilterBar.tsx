import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import { api, type Provider, type TreeFilter } from "../api/tauri";
import { Chip, PlainButton } from "../components/Button";
import { C } from "../theme";
import { useUi } from "../state/store";
import { pathPatternError } from "../utils/pathFilter";

const DAYS_WINDOWS = [7, 30, 0] as const;

export function FilterBar() {
  const providerFilter = useUi((s) => s.providerFilter);
  const daysWindow = useUi((s) => s.daysWindow);
  const cwdPattern = useUi((s) => s.cwdPattern);
  const grouping = useUi((s) => s.treeListGrouping);
  const groupSideSessions = useUi((s) => s.groupSideSessions);
  const searchQuery = useUi((s) => s.searchQuery);
  const searchScope = useUi((s) => s.searchScope);
  const selectedTreeId = useUi((s) => s.selectedTreeId);
  const selectedSessionId = useUi((s) => s.selectedSessionId);
  const setProvider = useUi((s) => s.setProviderFilter);
  const setDays = useUi((s) => s.setDaysWindow);
  const setCwdPattern = useUi((s) => s.setCwdPattern);
  const setGrouping = useUi((s) => s.setTreeListGrouping);
  const setGroupSideSessions = useUi((s) => s.setGroupSideSessions);
  const setSearchQuery = useUi((s) => s.setSearchQuery);
  const setSearchScope = useUi((s) => s.setSearchScope);
  const [pathFocused, setPathFocused] = useState(false);
  const [activeSuggestionIndex, setActiveSuggestionIndex] = useState(-1);

  const providers = useQuery({
    queryKey: ["providers"],
    queryFn: () => api.listProviders(),
  });
  const directoryFilter = useMemo<TreeFilter>(() => {
    const filter: TreeFilter = {};
    if (providerFilter) filter.provider = providerFilter;
    if (daysWindow > 0) filter.since_ts = Date.now() - daysWindow * 86_400_000;
    return filter;
  }, [providerFilter, daysWindow]);
  const directories = useQuery({
    queryKey: ["directories", directoryFilter],
    queryFn: () => api.listDirectories(directoryFilter),
  });
  const patternError = pathPatternError(cwdPattern);
  const directorySuggestions = useMemo(() => {
    const needle = cwdPattern.toLowerCase().replace(/[?*]+/g, "").trim();
    const candidates = directories.data ?? [];
    return candidates
      .filter((directory) => !needle || directory.path.toLowerCase().includes(needle))
      .slice(0, 10);
  }, [directories.data, cwdPattern]);

  useEffect(() => {
    setActiveSuggestionIndex(-1);
  }, [cwdPattern]);

  useEffect(() => {
    if (activeSuggestionIndex < 0) return;
    document
      .getElementById(`directory-suggestion-${activeSuggestionIndex}`)
      ?.scrollIntoView({ block: "nearest" });
  }, [activeSuggestionIndex]);

  const selectDirectorySuggestion = (index: number) => {
    const suggestion = directorySuggestions[index];
    if (!suggestion) return;
    setCwdPattern(suggestion.path);
    setPathFocused(false);
    setActiveSuggestionIndex(-1);
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 5, flexShrink: 0 }}>
      <div
        style={{
          display: "grid",
          gridTemplateColumns: `repeat(${(providers.data?.length ?? 0) + 1}, minmax(0, 1fr))`,
          gap: 4,
          minWidth: 0,
        }}
      >
        <Chip
          active={providerFilter === null}
          onClick={() => setProvider(null)}
          style={providerChip}
        >
          <span style={chipLabel}>all</span>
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
            style={providerChip}
          >
            <span style={chipLabel}>{p.provider}</span>
            <span style={chipCount}>{p.session_count}</span>
          </Chip>
        ))}
      </div>
      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          flexWrap: "wrap",
          gap: 4,
        }}
      >
        <div style={{ display: "flex", gap: 4, minWidth: 0 }}>
          <Chip active={grouping === "recent"} onClick={() => setGrouping("recent")}>
            recent
          </Chip>
          <Chip
            active={grouping === "directory"}
            onClick={() => setGrouping("directory")}
          >
            directory
          </Chip>
        </div>
        <div style={{ display: "flex", gap: 4, flexShrink: 0, marginLeft: "auto" }}>
          <Chip
            active={groupSideSessions}
            onClick={() => setGroupSideSessions(!groupSideSessions)}
            title="Fold side sessions into their parent session"
            style={{ flexShrink: 0, padding: "2px 6px", fontSize: 10 }}
          >
            group side
          </Chip>
          {DAYS_WINDOWS.map((d) => (
            <Chip
              key={d}
              active={daysWindow === d}
              onClick={() => setDays(d)}
              style={{ width: 44, flexShrink: 0 }}
            >
              {d === 0 ? "all" : `${d}d`}
            </Chip>
          ))}
        </div>
      </div>
      <div style={{ position: "relative" }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            background: C.bgInput,
            border: `1px solid ${patternError ? C.error : C.border}`,
            borderRadius: 4,
            minWidth: 0,
          }}
        >
          <input
            value={cwdPattern}
            onChange={(event) => {
              setCwdPattern(event.target.value);
              setPathFocused(true);
            }}
            onFocus={() => setPathFocused(true)}
            onBlur={() => {
              setPathFocused(false);
              setActiveSuggestionIndex(-1);
            }}
            onKeyDown={(event) => {
              if (!pathFocused || directorySuggestions.length === 0) return;
              if (event.key === "ArrowDown") {
                event.preventDefault();
                setActiveSuggestionIndex((index) =>
                  index >= directorySuggestions.length - 1 ? 0 : index + 1,
                );
              } else if (event.key === "ArrowUp") {
                event.preventDefault();
                setActiveSuggestionIndex((index) =>
                  index <= 0 ? directorySuggestions.length - 1 : index - 1,
                );
              } else if (event.key === "Enter" && activeSuggestionIndex >= 0) {
                event.preventDefault();
                selectDirectorySuggestion(activeSuggestionIndex);
              } else if (event.key === "Escape") {
                event.preventDefault();
                event.currentTarget.blur();
              }
            }}
            autoComplete="off"
            placeholder="directory or glob: /**/a/*/b"
            aria-label="Directory filter"
            aria-expanded={pathFocused && directorySuggestions.length > 0}
            aria-activedescendant={
              activeSuggestionIndex >= 0
                ? `directory-suggestion-${activeSuggestionIndex}`
                : undefined
            }
            title="Match a directory and all descendants. Supports *, ** and ?."
            style={{
              flex: 1,
              minWidth: 0,
              background: "transparent",
              color: C.text,
              border: 0,
              outline: 0,
              padding: "5px 7px",
              fontSize: 11,
            }}
          />
          {cwdPattern && (
            <PlainButton
              onClick={() => setCwdPattern("")}
              title="clear directory filter"
              style={{
                border: 0,
                background: "transparent",
                color: C.textDim,
                padding: "2px 7px",
                cursor: "pointer",
                fontSize: 13,
              }}
            >
              ×
            </PlainButton>
          )}
        </div>
        {pathFocused && directorySuggestions.length > 0 && (
          <div
            style={{
              position: "absolute",
              zIndex: 20,
              top: "calc(100% + 3px)",
              left: 0,
              right: 0,
              maxHeight: 230,
              overflowY: "auto",
              background: C.bgRaised,
              border: `1px solid ${C.borderStrong}`,
              borderRadius: 5,
              boxShadow: "0 8px 24px rgba(0, 0, 0, 0.45)",
              padding: 3,
            }}
          >
            {directorySuggestions.map((directory, index) => (
              <button
                key={directory.path}
                id={`directory-suggestion-${index}`}
                type="button"
                tabIndex={-1}
                role="option"
                aria-selected={activeSuggestionIndex === index}
                onClick={() => selectDirectorySuggestion(index)}
                onMouseEnter={() => setActiveSuggestionIndex(index)}
                title={directory.path}
                style={{
                  width: "100%",
                  minWidth: 0,
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  border: 0,
                  borderRadius: 3,
                  background: activeSuggestionIndex === index ? C.accent : "transparent",
                  color: C.textMuted,
                  padding: "5px 7px",
                  cursor: "pointer",
                  textAlign: "left",
                  fontSize: 10,
                  outline: "none",
                }}
              >
                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", flex: 1 }}>
                  {directory.path}
                </span>
                <span style={{ color: C.textFaint, flexShrink: 0 }}>
                  {directory.tree_count} trees
                </span>
              </button>
            ))}
          </div>
        )}
        {patternError && (
          <div style={{ color: C.error, fontSize: 10, marginTop: 3 }}>{patternError}</div>
        )}
      </div>
      <input
        value={searchQuery}
        onChange={(event) => setSearchQuery(event.target.value)}
        placeholder="fuzzy search…  ('foo for exact match)"
        aria-label="Fuzzy search"
        style={{
          width: "100%",
          minWidth: 0,
          boxSizing: "border-box",
          background: C.bgInput,
          color: C.text,
          border: `1px solid ${C.border}`,
          borderRadius: 4,
          padding: "4px 7px",
          fontSize: 12,
          outline: 0,
        }}
      />
      {searchQuery.trim() && selectedTreeId && (
        <div style={{ display: "flex", gap: 4 }}>
          <SearchScopeChip active={searchScope === "all"} onClick={() => setSearchScope("all")}>
            all
          </SearchScopeChip>
          <SearchScopeChip
            active={searchScope === "tree"}
            onClick={() => setSearchScope("tree")}
          >
            this tree
          </SearchScopeChip>
          {selectedSessionId && (
            <SearchScopeChip
              active={searchScope === "session"}
              onClick={() => setSearchScope("session")}
            >
              this session
            </SearchScopeChip>
          )}
        </div>
      )}
    </div>
  );
}

function SearchScopeChip({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <PlainButton
      onClick={onClick}
      style={{
        background: active ? C.accent : "transparent",
        color: active ? C.text : C.textFaint,
        border: `1px solid ${active ? C.borderStrong : C.border}`,
        borderRadius: 10,
        padding: "1px 8px",
        fontSize: 10,
        textTransform: "uppercase",
        letterSpacing: 0.4,
        cursor: "pointer",
      }}
    >
      {children}
    </PlainButton>
  );
}

const providerChip: React.CSSProperties = {
  width: "100%",
  minWidth: 0,
  padding: "2px 5px",
};

const chipLabel: React.CSSProperties = {
  overflow: "hidden",
  textOverflow: "ellipsis",
  whiteSpace: "nowrap",
  minWidth: 0,
};

const chipCount: React.CSSProperties = {
  background: C.bg,
  borderRadius: 8,
  padding: "0 5px",
  fontSize: 10,
  color: C.textDim,
};
