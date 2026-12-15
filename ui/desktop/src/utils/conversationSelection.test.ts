import { afterEach, describe, expect, it } from 'vitest';
import { MAX_QUOTE_CHARS } from './quotedText';
import {
  highlightedText,
  readConversationSelection,
  selectionReachesOutside,
  withoutEdgeBreaks,
} from './conversationSelection';

/** A conversation between two pieces of the page. */
function page(conversation: string): HTMLElement {
  document.body.innerHTML =
    `<h1 id="before">Chat title</h1><div id="root">${conversation}</div>` +
    `<p id="after">Composer hint</p>`;
  return document.querySelector<HTMLElement>('#root')!;
}

type Point = [selector: string, offset: number];

function nodeAt([selector, offset]: Point): [Node, number] {
  const element = document.querySelector(selector)!;
  // Offset -1 is the element itself, at 0: where a triple click ends.
  return offset < 0 ? [element, 0] : [element.firstChild!, offset];
}

function select(from: Point, to: Point) {
  document.getSelection()!.setBaseAndExtent(...nodeAt(from), ...nodeAt(to));
}

const end = (selector: string): Point => [
  selector,
  (document.querySelector(selector)!.firstChild as Text).length,
];

const TWO =
  '<div data-message-id="one"><p id="a">First words here</p></div>' +
  '<div data-message-id="two"><p id="b">Second words here</p></div>';

afterEach(() => {
  document.getSelection()!.removeAllRanges();
  document.body.innerHTML = '';
});

describe('reading the selection in a conversation', () => {
  it('reads part of one message', () => {
    const root = page(TWO);
    select(['#a', 6], ['#a', 11]);
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe('words');
    expect(read.ask).toEqual({ text: 'words' });
  });

  it('reads nothing from a caret, or from a selection that is all outside', () => {
    const root = page(TWO);
    select(['#a', 6], ['#a', 6]);
    expect(readConversationSelection(root)).toBeNull();
    select(['#before', 0], ['#before', 4]);
    expect(readConversationSelection(root)).toBeNull();
    document.getSelection()!.removeAllRanges();
    expect(readConversationSelection(root)).toBeNull();
  });

  it.each([
    ['the next message', '#a', '#b', 'First words here', 'one'],
    ['the page after the conversation', '#b', '#after', 'Second words here', 'two'],
  ])('reads a triple click that ends at the start of %s as its own paragraph', (...args) => {
    const [, from, to, text, message] = args;
    const root = page(TWO);
    select([from, 0], [to, -1]);
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe(text);
    expect(read.ask).toEqual({ text });
    const holder = read.range.commonAncestorContainer.parentElement!;
    expect(holder.closest<HTMLElement>('[data-message-id]')!.dataset.messageId).toBe(message);
  });

  it('reads across messages, whose range then belongs to neither', () => {
    const root = page(TWO);
    select(['#a', 6], ['#b', 6]);
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe('words hereSecond');
    expect(read.ask).toEqual({ text: 'words hereSecond' });
    expect((read.range.commonAncestorContainer as Element).closest('[data-message-id]')).toBeNull();
  });

  it('drops the page around the conversation from Copy and from the quotation', () => {
    const root = page(TWO);
    select(['#before', 5], ['#after', 8]);
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe('First words hereSecond words here');
    expect(read.ask).toEqual({ text: read.copy });
  });

  it("puts the person's own selection back, whichever way it was made", () => {
    const root = page(TWO);
    select(['#after', 8], ['#b', 7]);
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe('words here');
    const selection = document.getSelection()!;
    expect([selection.anchorNode, selection.anchorOffset]).toEqual(nodeAt(['#after', 8]));
    expect([selection.focusNode, selection.focusOffset]).toEqual(nodeAt(['#b', 7]));
  });

  it('leaves out text that is not on the screen', () => {
    const root = page(
      '<p id="a">Shown</p><span class="sr-only">Status: done</span><p hidden>Hidden</p>' +
        '<div inert><p>Inert</p></div><p id="b">Also shown</p>'
    );
    select(['#a', 0], end('#b'));
    const range = document.getSelection()!.getRangeAt(0);
    expect(highlightedText(range).map(({ node }) => node.data)).toEqual(['Shown', 'Also shown']);
    expect(readConversationSelection(root)).not.toBeNull();
  });

  it('counts nothing under the fold of a collapsed message without a layout to measure', () => {
    const root = page(
      '<div id="bubble"><div data-user-prose data-clamped="true"><p id="a">Long words</p></div></div>' +
        '<p id="b">Next answer</p>'
    );
    select(['#a', 0], ['#a', 4]);
    expect(readConversationSelection(root)).toBeNull();
    select(['#a', 0], end('#b'));
    expect(readConversationSelection(root)!.copy).toBe('Next answer');
  });
});

describe('what a quotation may carry', () => {
  it('marks the place of another quotation it leaves out', () => {
    const root = page(
      '<div data-user-prose><p id="a">Mine before</p><span class="br-quote-chip">Theirs</span>' +
        '<p id="b">mine after</p></div>'
    );
    select(['#a', 0], end('#b'));
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe('Mine beforeTheirsmine after');
    expect(read.ask).toEqual({ text: 'Mine before\n[…]\nmine after' });
  });

  it('says why when nothing of the selection may be quoted', () => {
    const root = page('<span class="br-quote-chip" id="a">Theirs</span>');
    select(['#a', 0], end('#a'));
    expect(readConversationSelection(root)).toMatchObject({
      copy: 'Theirs',
      ask: { unavailable: 'This text is already a quotation.' },
    });
  });

  it.each([
    ['a key', `gsk_${'a'.repeat(40)}`, 'This message may hold an API key.'],
    ['internal tags', 'see &lt;tool-output&gt;', 'This message contains internal tags.'],
  ])('holds back a whole message of mine with %s, even for its other words', (...args) => {
    const [, held, unavailable] = args;
    const root = page(
      `<div data-user-prose id="a">Harmless words\n${held}</div><p id="b">Answer</p>`
    );
    select(['#a', 0], ['#a', 8]);
    const read = readConversationSelection(root)!;
    expect(read.copy).toBe('Harmless');
    expect(read.ask).toEqual({ unavailable });
    select(['#a', 0], end('#b'));
    expect(readConversationSelection(root)!.ask).toEqual({ text: 'Answer' });
  });

  it('quotes the same words in an answer, which is not a message of mine', () => {
    const root = page('<p id="a">The &lt;system&gt; tag</p>');
    select(['#a', 0], end('#a'));
    expect(readConversationSelection(root)!.ask).toEqual({ text: 'The <system> tag' });
  });

  it('quotes up to the limit and names it past it', () => {
    const root = page(`<p id="a">${'x'.repeat(MAX_QUOTE_CHARS + 1)}</p>`);
    select(['#a', 1], end('#a'));
    expect(readConversationSelection(root)!.ask).toEqual({ text: 'x'.repeat(MAX_QUOTE_CHARS) });
    select(['#a', 0], end('#a'));
    const read = readConversationSelection(root)!;
    expect(read.copy).toHaveLength(MAX_QUOTE_CHARS + 1);
    expect(read.ask).toEqual({ unavailable: 'Select at most 16,000 characters.' });
  });

  it('refuses a broken character, which a quotation could not carry back', () => {
    const root = page('<p id="a"></p>');
    document.querySelector('#a')!.append('half \ud83e');
    select(['#a', 0], end('#a'));
    expect(readConversationSelection(root)!.ask).toEqual({
      unavailable: "This text has a character that can't be quoted.",
    });
  });

  it.each(['data-active-group="false"', 'inert'])('asks for the pane first under %s', (state) => {
    const root = page(TWO);
    root.outerHTML = `<div ${state}>${root.outerHTML}</div>`;
    select(['#a', 0], end('#a'));
    const read = readConversationSelection(document.querySelector<HTMLElement>('#root')!);
    // An inert pane shows no selectable text at all; an inactive one still copies.
    if (state === 'inert') expect(read).toBeNull();
    else
      expect(read).toMatchObject({
        copy: 'First words here',
        ask: { unavailable: "Select this chat's pane first." },
      });
  });
});

describe('a selection and one box in it', () => {
  it('tells a selection about the box from one that runs past it', () => {
    page(`<p id="a">Before</p><div id="box"><p id="in">Cell</p></div><p id="b">After</p>`);
    const box = document.querySelector<HTMLElement>('#box')!;
    const target = document.querySelector('#in')!;
    expect(selectionReachesOutside(box, target)).toBe(false);
    select(['#in', 0], end('#in'));
    expect(selectionReachesOutside(box, target)).toBe(false);
    select(['#in', 0], ['#b', -1]);
    expect(selectionReachesOutside(box, target)).toBe(false);
    select(['#in', 0], ['#b', 2]);
    expect(selectionReachesOutside(box, target)).toBe(true);
    select(['#a', 0], end('#a'));
    expect(selectionReachesOutside(box, target)).toBe(false);
  });

  it('trims the line breaks of the empty block it ended in, and no other space', () => {
    expect(withoutEdgeBreaks('\n\n  indented\n\nlast  \n\n')).toBe('  indented\n\nlast  ');
  });
});
