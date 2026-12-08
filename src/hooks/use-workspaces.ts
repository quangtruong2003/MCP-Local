import { useCallback, useRef, useState } from "react";
import { api, parseErrorMessage } from "../api";
import type { Workspace } from "../api";

export function useWorkspaces(reportError: (m: string) => void) {
  const [workspaces, setWorkspaces] = useState<Workspace[]>([]);

  const revision = useRef(0);
  const reloadWorkspaces = useCallback(async () => {
    const request = ++revision.current;
    try {
      const rows = await api.listWorkspaces();
      if (request === revision.current) setWorkspaces(rows);
    } catch (err) {
      if (request === revision.current) reportError(parseErrorMessage(err));
    }
  }, [reportError]);

  return { workspaces, reloadWorkspaces };
}
