import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';

interface CrewColumn {
  host: HTMLDivElement | null;
  setHost: (host: HTMLDivElement | null) => void;
  /** Null returns the rail to the cross-workspace unread count outside Crew. */
  badge: number | null;
  setBadge: (count: number | null) => void;
}

const ColumnContext = createContext<CrewColumn | null>(null);

export function CrewColumnProvider({ children }: { children: ReactNode }) {
  const [host, setHost] = useState<HTMLDivElement | null>(null);
  const [badge, setBadge] = useState<number | null>(null);
  const value = useMemo(() => ({ host, setHost, badge, setBadge }), [host, badge]);
  return <ColumnContext.Provider value={value}>{children}</ColumnContext.Provider>;
}

export const useCrewColumn = () => useContext(ColumnContext);
