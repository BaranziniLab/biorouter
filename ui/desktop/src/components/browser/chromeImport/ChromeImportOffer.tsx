import { Button } from '../../ui/button';
import { CHROME_IMPORT_COPY as COPY } from './copy';
import { chromeImportBridge, refreshChromeImportStatus } from './useChromeImportStatus';
import '../../artifacts/web/web.css';

/**
 * The first use offer (BB-21): the first time the Biorouter Browser opens a page the person asked
 * for, and Chrome is on this computer, one row above the page asks once whether to bring Chrome's
 * logins and bookmarks. **Not now** dismisses it for good; Settings and the ⋯ menu still offer it.
 *
 * It is one of the rows of `web/PageNotices.tsx`: the page stays on screen below it.
 */
export function ChromeImportOffer({
  onImport,
  onNotNow,
}: {
  onImport: () => void;
  onNotNow: () => void;
}) {
  return (
    <div className="br-page-row" data-testid="chrome-import-offer">
      <div className="br-page-row__say">
        <p className="br-page-row__text" role="status">
          {COPY.offerTitle}
        </p>
      </div>
      <div className="br-page-row__actions">
        <Button
          type="button"
          variant="ghost"
          size="xs"
          onClick={onImport}
          data-testid="chrome-import-offer-import"
        >
          {COPY.open}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          data-testid="chrome-import-offer-not-now"
          onClick={() => {
            onNotNow();
            void chromeImportBridge()
              ?.dismissOffer()
              .then(() => refreshChromeImportStatus());
          }}
        >
          {COPY.notNow}
        </Button>
      </div>
    </div>
  );
}
