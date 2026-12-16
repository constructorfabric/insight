/* eslint-disable react-refresh/only-export-components -- the frame and
   usePageTitle share one override slot; splitting them would hide that. */
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";

import { useRouterState } from "@tanstack/react-router";

import { authStore } from "@/auth/auth-store";
import { appTitle, documentTitle, titleScreenPath } from "@/lib/portal/document-title";

interface TitleSubject {
  pathname: string;
  subject: string;
}

const TitleSubjectContext = createContext<(subject: string | null) => void>(
  () => {}
);

export function PortalDocumentTitle({ children }: { children: ReactNode }) {
  const pathname = useRouterState({
    select: (state) => state.location.pathname,
  });

  return (
    <DocumentTitleFrame pathname={pathname} screenPath={titleScreenPath(pathname)}>
      {children}
    </DocumentTitleFrame>
  );
}

export function DocumentTitleFrame({
  pathname,
  screenPath,
  children,
}: {
  pathname: string;
  screenPath: string;
  children: ReactNode;
}) {
  const [override, setOverride] = useState<TitleSubject | null>(null);
  const app = useAppTitle();
  const subject = override?.pathname === pathname ? override.subject : null;
  const shown = documentTitle(screenPath, subject, app);

  useEffect(() => {
    document.title = shown;
  }, [shown]);

  useEffect(() => {
    return () => {
      document.title = app;
    };
  }, [app]);

  const publish = useCallback(
    (next: string | null) => {
      const trimmed = next?.trim();
      setOverride(trimmed ? { pathname, subject: trimmed } : null);
    },
    [pathname]
  );

  return (
    <TitleSubjectContext.Provider value={publish}>
      {children}
    </TitleSubjectContext.Provider>
  );
}

function useAppTitle(): string {
  const { session } = useSyncExternalStore(
    authStore.subscribe,
    authStore.getSnapshot,
    authStore.getSnapshot
  );
  return appTitle(session?.tenantDisplayName);
}

export function usePageTitle(subject: string | null): void {
  const publish = useContext(TitleSubjectContext);

  useEffect(() => {
    publish(subject);
    return () => publish(null);
  }, [publish, subject]);
}
