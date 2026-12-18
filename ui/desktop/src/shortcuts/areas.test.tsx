import { act, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { focusMessageBox, focusTerminal, moveToArea, trackAreas } from './areas';

/** The window with everything open: conversations, a chat, its message box, the panel, a terminal. */
function Chat({
  id,
  active = true,
  small = false,
}: {
  id: string;
  active?: boolean;
  small?: boolean;
}) {
  return (
    <section data-chat-group-id={id} data-active-group={active}>
      <div inert={small}>
        <div data-preview-transcript="">
          <div className="br-scroll-viewport" data-testid={`answer ${id}`}>
            <a href="#source">Source {id}</a>
          </div>
        </div>
        <div>
          <div className="biorouter-composer-card">
            <button>Add {id}</button>
            <textarea
              className="br-composer-input"
              aria-label={`Message ${id}`}
              defaultValue="Hi"
            />
          </div>
          <button>Model {id}</button>
        </div>
      </div>
    </section>
  );
}

const Conversations = () => (
  <nav id="conversations-column">
    <button>New folder</button>
    <a href="#one" aria-current="page">
      This chat
    </a>
  </nav>
);

const Panel = () => (
  <aside data-br-panel-artifact="chat:one">
    <button role="tab" aria-selected="false">
      figure.svg
    </button>
    <button role="tab" aria-selected="true">
      notes.md
    </button>
    <button>Close panel</button>
  </aside>
);

const Terminal = () => (
  <section data-testid="in-app-terminal-dock">
    <button>New terminal</button>
    <textarea className="xterm-helper-textarea" aria-label="Terminal" />
  </section>
);

let stop = () => {};
beforeEach(() => (stop = trackAreas()));
afterEach(() => stop());

const move = (offset: 1 | -1) => act(() => moveToArea(offset));
const focus = (label: string) => act(() => screen.getByText(label).focus());
/** Where the keyboard is, as a person would say it. */
const here = () => {
  const element = document.activeElement!;
  return (
    element.getAttribute('aria-label') ?? element.getAttribute('data-testid') ?? element.textContent
  );
};

function open() {
  return render(
    <>
      <Conversations />
      <main className="biorouter-route-surface">
        <Chat id="one" />
        <Panel />
        <Terminal />
      </main>
    </>
  );
}

describe('Next area and Previous area', () => {
  // The panel and the terminal are inside their pane in the app; here the page stands for it.
  const inPane = () =>
    render(
      <>
        <Conversations />
        <main className="biorouter-route-surface">
          <div data-preview-transcript="">
            <div className="br-scroll-viewport" data-testid="answer">
              <a href="#source">Source</a>
            </div>
          </div>
          <div>
            <div className="biorouter-composer-card">
              <textarea className="br-composer-input" aria-label="Message" />
            </div>
            <button>Model</button>
          </div>
          <Panel />
          <Terminal />
        </main>
      </>
    );

  it('go through what is on screen, and around', () => {
    inPane();
    const there: (string | null)[] = [];
    for (let press = 0; press < 6; press += 1) {
      move(1);
      there.push(here());
    }
    const round = ['This chat', 'answer', 'Message', 'notes.md', 'Terminal'];
    expect(there).toEqual([...round, round[0]]);
    const back: (string | null)[] = [];
    for (let press = 0; press < 5; press += 1) {
      move(-1);
      back.push(here());
    }
    expect(back).toEqual([...round].reverse());
  });

  it('go back to what had the keyboard there, and always to the field of the message box', () => {
    inPane();
    focus('New folder');
    move(1);
    focus('Source');
    move(1);
    focus('Model');
    move(-1);
    expect(here()).toBe('Source');
    move(-1);
    expect(here()).toBe('New folder');
    move(1);
    move(1);
    expect(here()).toBe('Message');
  });

  it('leave out what is closed, and a page that is one place stays put', () => {
    render(
      <main className="biorouter-route-surface">
        <button>On the page</button>
      </main>
    );
    focus('On the page');
    expect(moveToArea(1)).toBe(false);
    expect(here()).toBe('On the page');
  });
});

describe('the pane in use', () => {
  it('is the one whose message box and terminal the keys go to', () => {
    render(
      <>
        <Chat id="one" active={false} />
        <Chat id="two" />
        <Terminal />
      </>
    );
    expect(focusMessageBox()).toBe(true);
    expect(here()).toBe('Message two');
    // That terminal belongs to neither pane.
    expect(focusTerminal()).toBe(false);
  });

  it('has none while it is too small for its chat', () => {
    render(<Chat id="one" small />);
    expect(focusMessageBox()).toBe(false);
    expect(document.body).toHaveFocus();
  });
});

describe('Message Box', () => {
  it('puts the cursor after what is written', () => {
    open();
    expect(focusMessageBox()).toBe(true);
    expect(screen.getByLabelText<HTMLTextAreaElement>('Message one').selectionStart).toBe(2);
  });
});
