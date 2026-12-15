import { getSession } from '../../api';
import { userActionHeaders } from '../../utils/userAction';
import { takeClosedTab, type ClosedTab } from './closedTabs';
import { requestTab } from './newTabRegistry';

/** Gone means deleted. Anything else that goes wrong is for the chat to say once it is open. */
async function stillThere({ sessionId }: ClosedTab): Promise<boolean> {
  const { response } = await getSession({
    path: { session_id: sessionId },
    query: { metadata_only: true },
    headers: await userActionHeaders(),
  });
  // Absent when the request never completed, whatever the type says.
  return (response as Response | undefined)?.status !== 404;
}

/** One at a time: two quick presses open two tabs, each in the place it had. */
let last: Promise<void> = Promise.resolve();

/**
 * Opens the last tab closed in this window whose chat still exists. Nothing happens when there is
 * none.
 *
 * @param openChats Opens the chat page, where the tab waits to be opened.
 */
export function reopenClosedTab(openChats: () => void): Promise<void> {
  last = last.then(async () => {
    const tab = await takeClosedTab(stillThere);
    if (tab && !requestTab({ kind: 'reopen', tab })) openChats();
  });
  return last;
}
