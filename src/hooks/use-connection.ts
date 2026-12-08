import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, parseErrorMessage } from "../api";
import type { ConnectionStatus } from "../api";
import { subscribeToStatus } from "./subscribe-to-status";

export function useConnection(
  reportError: (m: string) => void,
  onConnectionEvent?: () => void,
) {
  const [connection, applyConnection] = useState<ConnectionStatus | null>(null);
  const revision=useRef(0);
  const setConnection=useCallback((status:ConnectionStatus)=>{revision.current++;applyConnection(status);},[]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void (async () => {
      try {
        let snapshotRevision=revision.current;
        const stop = await subscribeToStatus({
          readStatus: () => { snapshotRevision=revision.current; return api.connectionStatus(); },
          onSnapshot: status => { if (!disposed && snapshotRevision===revision.current) setConnection(status); },
          onReadError: err => { if(!disposed) reportError(parseErrorMessage(err)); },
          listenStatus: (onStatus) =>
            listen<ConnectionStatus>("connection-status", (e) => onStatus(e.payload)),
          onStatus: (status) => {
            if (!disposed) setConnection(status);
          },
          onEvent: () => { if (!disposed) onConnectionEvent?.(); },
        });
        if (disposed) stop();
        else unlisten = stop;
      } catch (err) {
        if (!disposed) reportError(parseErrorMessage(err));
      }
    })();
    return () => {
      disposed = true;
      unlisten?.();
    };
    // Mount-once subscription; handlers are stable enough for this shell.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const refreshConnection = useCallback(async () => {
    const request=++revision.current;
    try {
      const status=await api.connectionStatus();
      if(request===revision.current)applyConnection(status);
    } catch (err) {
      if(request===revision.current)reportError(parseErrorMessage(err));
    }
  }, [reportError]);

  useEffect(()=>{
    function visible(){if(!document.hidden)void refreshConnection();}
    document.addEventListener('visibilitychange',visible);
    return()=>document.removeEventListener('visibilitychange',visible);
  },[refreshConnection]);

  return { connection, refreshConnection, setConnection };
}
