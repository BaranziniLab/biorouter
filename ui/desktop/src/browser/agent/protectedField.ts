/// <reference lib="es2021.weakref" />
import words from '../../../../../crates/biorouter-mcp/src/protected_fields/words.json';

/**
 * The one rule for a field the agent may never type into, read or picture (BB-13): a password, a
 * one time code, a payment card value, an API key, or text the page itself masks.
 *
 * Typing, filling, pressing, choosing, dragging, snapshots and pictures all ask it. It runs in the
 * page, in Biorouter's isolated world, from the two functions below embedded with `toString()`, so
 * neither may use anything outside its own body. The words are data
 * (`crates/biorouter-mcp/src/protected_fields/words.json`), shared with Biorouter Copilot and with
 * the forms Biorouter draws itself, and `cases.json` beside them is the table every reader passes.
 *
 * The evidence, first match wins:
 *
 * 1. Hard facts, which nothing overrides: the field is a password input now, was one earlier in this
 *    document or shows what one beside it holds; the page masks its text; `autocomplete` says one
 *    time code, card, or `current-password` (but not on the user name box beside a password).
 * 2. Strong words in the label, description, placeholder, or at the end of the name: "password",
 *    "verification code", "API token", "card number".
 * 3. Weak words ("PIN", "Token", "Security code") only when they are the whole label, and the ones
 *    a clinic also uses ("PWd", "CVC", "MFA") only when the form has one more sign: a card, a user
 *    name, a button that signs in. A box with no words of its own is read by the ones around it.
 * 4. Boxes of one character each are judged as a group.
 * 5. `new-password` proves nothing alone. Research forms put it on every text box to stop the
 *    browser filling it in (REDCap does), so it counts only beside a show or hide control, on a
 *    box the page itself calls `pass1` or `pwd`, or in a sign-in form.
 *
 * Nothing the model, the page or a tool argument says turns it off, and the chat's privacy tier is
 * not an input. What it cannot see: a page that draws a secret as plain text from the start under
 * a harmless label.
 */

export type ProtectedKind = 'password' | 'code' | 'card' | 'key' | 'masked';

/** Why a field is protected. Never page text. */
export type ProtectedReason =
  | 'password-input'
  | 'was-password'
  | 'masked-text'
  | 'autocomplete-code'
  | 'autocomplete-card'
  | 'autocomplete-password'
  | 'says'
  | 'beside-card'
  | 'split-code'
  | 'sign-in';

export type ProtectedField = {
  kind: ProtectedKind;
  reason: ProtectedReason;
  /** Whether it holds nothing. The value itself, and how long it is, never leave the page. */
  empty: boolean;
};

export type ProtectedWords = typeof words;

export const PROTECTED_WORDS: ProtectedWords = words;

/** What the words alone say about one label, name or description. */
export type WordVerdict =
  | { kind: Exclude<ProtectedKind, 'masked'>; weight: 'strong' | 'weak' }
  /** "Code" and nothing else: a one time code only when the page says one was sent. */
  | { kind: 'bare-code' }
  /** It names one of these things, but as a topic: "Password policy", "Study card number". */
  | { kind: 'topic' };

export type WordRule = {
  label(text: string): WordVerdict | null;
  description(text: string): WordVerdict | null;
  name(text: string): WordVerdict | null;
  /** The text around a field says that a code was sent, or where one is shown. */
  codeWasSent(text: string): boolean;
  /** A row of boxes is about something of its own: "Participant code", "Date of birth". */
  otherSubject(text: string): boolean;
  /** The label is a user name or an email address. */
  identity(text: string): boolean;
  /**
   * Expiry, CVC or the name on the card: protected only beside a card number. `all` adds the words
   * that say so only as the whole label: "Month", "CID".
   */
  cardRest(text: string, all: boolean): boolean;
  /** What a button says when it signs a person in (`whole`), or how such a form's heading begins. */
  signIn(text: string, whole: boolean): boolean;
  /** The words of a show or hide control, and whether they name the password. */
  reveal(text: string): 'password' | 'any' | null;
  /** The text without the words that carry no meaning ("Enter your", "*"). */
  bare(text: string): string;
  /** It says nothing about the field but that it is one: "", "Enter the code", "1234". */
  neutral(text: string): boolean;
  /** One box of a row of boxes: "Digit 3". */
  oneDigit(text: string): boolean;
  /** An example or a mask in place of words: "123456", "XXX-XXX". */
  blank(text: string): boolean;
  /** Which box of a group it is and nothing else: "Digits group 1 of 4". */
  place(text: string): boolean;
  /**
   * An abbreviation that is a measurement or a device in a clinic ("PWd", "CVC", "MFA"): a form
   * must show one more sign that it means the secret.
   */
  needsSign(text: string): boolean;
  /** What a card number is called where the form says it takes a payment: "Number", "PAN". */
  cardNumberHere(text: string): boolean;
  /** Four groups of four digits: "1234 1234 1234 1234". */
  cardExample(text: string): boolean;
  /** Only the expiry of a card, or of something else that expires. */
  expiry(text: string): boolean;
  /** A heading or a button about a payment. */
  paying(text: string): boolean;
  /** What a button says when it checks who a person is, besides signing in. */
  proves(text: string): boolean;
  /** The label is a user name. An email address is asked for in any form. */
  account(text: string): boolean;
  /** The name a program gives the field is about something plain: `phone`, `last_name`. */
  namesOther(text: string): boolean;
  /**
   * A label that says what a field's short name stands for, so the name is no password: "PWd" or
   * "Posterior wall, diastole" on `pwd`, "Pass rate" on `pass`.
   */
  explains(label: string, name: string): boolean;
  /**
   * For the forms Biorouter draws, which have only a label to go by: any mention of one of these
   * things counts, unless the label plainly asks about something else.
   */
  form(text: string): boolean;
};

/** Self-contained: embedded in the page with `toString()`. */
export function protectedWordRule(words: ProtectedWords): WordRule {
  type Kind = 'password' | 'code' | 'card' | 'key';
  type Table = Partial<Record<Kind, string[]>>;
  const KINDS: Kind[] = ['password', 'code', 'card', 'key'];
  const plain = (text: string) =>
    String(text || '')
      .slice(0, 600)
      .replace(/#/g, ' number ')
      .normalize('NFKD')
      .replace(/\p{M}+/gu, '')
      .toLowerCase()
      .replace(/\u03c2/g, '\u03c3');
  const tokens = (text: string): string[] => plain(text).match(/[\p{L}\p{N}]+/gu) || [];
  const phrases = (list: string[]) => list.map(tokens).filter((phrase) => phrase.length > 0);
  const byKind = (...tables: Table[]) =>
    KINDS.map((kind) => ({ kind, list: phrases(tables.flatMap((table) => table[kind] || [])) }));
  const squash = (text: string) => plain(text).replace(/\s+/g, '');
  const strongNames = byKind(words.strong);
  const strong = byKind(words.strong, words.labelOnly);
  const weak = byKind(words.weak);
  const nameEnds = byKind(words.nameEnds);
  const nameWhole = byKind(words.nameWhole);
  const nameWeak = byKind(words.weak, words.nameWeak);
  const unspaced = KINDS.map((kind) => ({
    kind,
    part: ((words.unspaced as Table)[kind] || []).map(squash),
    whole: ((words.unspacedWhole as Table)[kind] || []).map(squash),
  }));
  const unspacedTopic = words.unspacedTopic.map(squash);
  const cardNumber = phrases(words.cardNumber);
  const cardRestList = phrases(words.cardRest);
  const cardRestWhole = phrases(words.cardRestWhole);
  const cardNumberWhole = phrases(words.cardNumberWhole);
  const expiryList = phrases(words.expiry);
  const payingList = phrases(words.paying);
  const provesList = phrases(words.proves);
  const needsSignList = byKind(words.needsSign).flatMap(({ list }) => list);
  const topicBefore = phrases(words.topicBefore);
  const topicSaid = phrases(words.topicSaid);
  const question = phrases(words.question);
  const identityList = phrases(words.identity);
  const signInList = phrases(words.signIn);
  const revealList = phrases(words.reveal);
  const sentList = phrases(words.sent);
  const delivered = phrases(words.delivered);
  const deliveredApart = phrases(words.deliveredApart);
  const contact = phrases(words.contact);
  const askBelow = phrases(words.askBelow);
  const askBelowWhat = phrases(words.askBelowWhat);
  const set = (list: string[]) => new Set(list.map((word) => tokens(word).join(' ')));
  const asked = set(words.asked);
  const askedOther = phrases(words.askedOther);
  const askedAfter = set(words.askedAfter);
  const cardPay = set(words.cardPay);
  const topicAfter = set(words.topicAfter);
  const ask = set(words.ask);
  const not = set(words.not);
  const filler = set(words.filler);
  const hint = set(words.hint);
  const neutralWords = set(words.neutral);
  const bareCode = set(words.bareCode);
  const codeOther = set(words.codeOther);
  const boxOther = set(words.boxOther);
  const placeWords = set([...words.place, ...words.neutral]);
  const nameOther = set(words.nameOther);
  const signInAfter = set(words.signInAfter);
  const sentTo = set(words.sentTo);
  const nameTail = set(words.nameTail);
  const nameFiller = set(words.nameFiller);
  const nameChannel = set(words.nameChannel);

  const at = (all: string[], phrase: string[], start: number) =>
    phrase.every((word, i) => all[start + i] === word);
  const find = (all: string[], phrase: string[], from = 0) => {
    for (let i = from; i + phrase.length <= all.length; i += 1) if (at(all, phrase, i)) return i;
    return -1;
  };
  const has = (all: string[], list: string[][]) => list.some((phrase) => find(all, phrase) >= 0);
  const same = (a: string[], b: string[]) => a.length === b.length && at(a, b, 0);
  const isNumber = (word: string) => /^\p{N}+$/u.test(word);
  const empty = (word: string) => filler.has(word) || isNumber(word);
  const meaning = (all: string[]) => all.filter((word) => !empty(word));
  const sentences = (text: string) =>
    String(text || '')
      .slice(0, 600)
      .split(/[.!?;:\n。！？；：]+/u)
      .map(tokens)
      .filter((all) => all.length > 0);

  /** Only filler between a word that asks ("Enter") and position `end`. */
  const askedFor = (all: string[], end: number) => {
    for (let i = end - 1; i >= 0; i -= 1) {
      if (ask.has(all[i])) return true;
      if (!empty(all[i])) return false;
    }
    return false;
  };
  const isQuestion = (all: string[]) =>
    all.length > 2 && question.some((phrase) => at(all, phrase, 0));
  /** "Type it here", "enter a new one": it asks for what the sentence before only talked about. */
  const asksBelow = (text: string) =>
    sentences(text).some((all) =>
      askBelow.some((phrase) => {
        for (let i = find(all, phrase); i >= 0; i = find(all, phrase, i + 1)) {
          // "Do not paste it here", "don't".
          const before = all.slice(Math.max(0, i - 2), i).some((word) => not.has(word));
          if (!before && askBelowWhat.some((what) => at(all, what, i + phrase.length))) return true;
        }
        return false;
      })
    );
  /** "Password policy", and "Kit code sent to the site", which has a code of its own. */
  const isOther = (all: string[], start: number, end: number) =>
    topicAfter.has(all[end] || '') ||
    (bareCode.has(all[start]) && codeOther.has(all[start - 1] || ''));
  /**
   * A phrase that is talked about rather than asked for: `about` a thing of its own ("Password
   * policy"), or only `said`, in a question, as forgotten or with a "not", which a request beside
   * it undoes.
   */
  const talkOf = (all: string[], start: number, end: number): 'about' | 'said' | null => {
    if (isOther(all, start, end)) return 'about';
    const before = all.slice(0, start);
    if (before.some((word) => not.has(word))) return 'said';
    if (askedFor(all, start)) return null;
    if (isQuestion(all) || has(before, topicSaid)) return 'said';
    return has(before, topicBefore) ? 'about' : null;
  };
  const unspacedVerdict = (text: string): WordVerdict | null => {
    const all = squash(text);
    if (!/[\u0250-\uffff]/.test(all)) return null;
    for (const { kind, part, whole } of unspaced) {
      if (part.some((word) => all.includes(word))) {
        return unspacedTopic.some((word) => all.includes(word))
          ? { kind: 'topic' }
          : { kind, weight: 'strong' };
      }
      if (whole.some((word) => all.replace(/[^\p{L}\p{N}]+/gu, '') === word))
        return { kind, weight: 'weak' };
    }
    return null;
  };
  type Strong = { hit: Kind | null; about: boolean; said: Kind | null };
  /** Strong words of one sentence. `onlyAsked` keeps only what the sentence asks for. */
  const strongIn = (all: string[], onlyAsked: boolean): Strong => {
    const out: Strong = { hit: null, about: false, said: null };
    const wants = (kind: Kind, start: number, end: number) => {
      const talk = talkOf(all, start, end);
      if (talk === 'about') out.about = true;
      else if (talk) out.said = out.said || kind;
      else if (!onlyAsked || askedFor(all, start) || meaning(all.slice(0, start)).length === 0)
        out.hit = kind;
      return out.hit !== null;
    };
    for (const { kind, list } of strong) {
      for (const phrase of list) {
        for (let i = find(all, phrase); i >= 0; i = find(all, phrase, i + 1))
          if (wants(kind, i, i + phrase.length)) return out;
      }
    }
    for (const phrase of cardNumber) {
      const i = find(all, phrase);
      if (i < 0) continue;
      const end = i + phrase.length;
      const rest = [
        ...meaning(all.slice(0, i)),
        ...meaning(all.slice(end)).filter((word) => !hint.has(word) && word !== 'card'),
      ];
      if (rest.length > 0 && !rest.some((word) => cardPay.has(word))) out.about = true;
      else if (wants('card', i, end)) return out;
    }
    // "OTP" and "MFA" are other things too: they count where the words ask for one.
    all.forEach((word, i) => {
      if (!asked.has(word) || out.hit) return;
      const next = all[i + 1];
      const wanted = askedFor(all, i) || /^(?:your|my)$/.test(all[i - 1] || '');
      if (wanted && (next === undefined || askedAfter.has(next))) wants('code', i, i + 1);
    });
    return out;
  };
  /** The first "code" with no word of its own before it: "the code", never "site code". */
  const codeAt = (all: string[]) =>
    all.findIndex((word, i) => bareCode.has(word) && !codeOther.has(all[i - 1] || ''));
  /** The sentence is about a code that reached the person: "the code we emailed you". */
  const arrives = (all: string[]) =>
    has(all, delivered) || (has(all, sentList) && all.some((word) => sentTo.has(word)));
  /** The same for a label, which can also be about somebody else's code. */
  const labelArrives = (all: string[]) => {
    const i = codeAt(all);
    if (i < 0 || !arrives(all)) return false;
    const before = all.slice(0, i);
    if (before.some((word) => not.has(word)) || has(before, contact)) return false;
    return askedFor(all, i) || !isQuestion(all);
  };
  /** The words are one of `list` and nothing more, but for "Enter your" and "(no spaces)". */
  const whole = (text: string, list: string[][]) => {
    const all = tokens(text);
    const rest = meaning(all);
    const short = rest.filter((word) => !hint.has(word));
    return list.some((phrase) => [all, rest, short].some((said) => same(said, phrase)));
  };

  const label = (text: string): WordVerdict | null => {
    const foreign = unspacedVerdict(text);
    if (foreign) return foreign;
    let about = false;
    let said: Kind | null = null;
    const all = sentences(text);
    for (const sentence of all) {
      const found = strongIn(sentence, false);
      if (found.hit) return { kind: found.hit, weight: 'strong' };
      about = about || found.about;
      said = said || found.said;
    }
    if (all.some(labelArrives)) return { kind: 'code', weight: 'strong' };
    if (said && asksBelow(text)) return { kind: said, weight: 'strong' };
    if (about || said) return { kind: 'topic' };
    const rest = meaning(tokens(text));
    for (const { kind, list } of weak) {
      // "Enter your clave de acceso": its own "de" is a word without meaning too.
      if (whole(text, list) || (rest.length > 0 && list.some((it) => same(rest, meaning(it)))))
        return { kind, weight: 'weak' };
    }
    if (rest.length === 1 && bareCode.has(rest[0])) return { kind: 'bare-code' };
    return rest.some((word) => asked.has(word)) || has(rest, askedOther) ? { kind: 'topic' } : null;
  };

  const description = (text: string): WordVerdict | null => {
    for (const all of sentences(text)) {
      const { hit } = strongIn(all, true);
      if (hit) return { kind: hit, weight: 'strong' };
    }
    return null;
  };

  const nameTokens = (text: string) =>
    tokens(
      String(text || '')
        .slice(0, 200)
        .replace(/([\p{Ll}\p{N}])(\p{Lu})/gu, '$1 $2')
        .replace(/(\p{Lu}+)(\p{Lu}\p{Ll})/gu, '$1 $2')
    )
      .map((word) => word.replace(/^(\p{L}+)\p{N}+$/u, '$1'))
      .filter((word) => !isNumber(word));

  const name = (text: string): WordVerdict | null => {
    const all = nameTokens(text);
    while (all.length > 1 && nameTail.has(all[all.length - 1])) all.pop();
    if (all.length === 0) return null;
    const endsWith = (phrase: string[]) => {
      const want = phrase.join('');
      let have = '';
      for (let i = all.length - 1; i >= 0 && have.length < want.length; i -= 1) {
        have = all[i] + have;
        if (have === want) return i;
      }
      return -1;
    };
    for (const { kind, list } of [...strongNames, ...nameEnds]) {
      for (const phrase of list) if (endsWith(phrase) >= 0) return { kind, weight: 'strong' };
    }
    if (/(?:password|passwd|passphrase)$/.test(all[all.length - 1]))
      return { kind: 'password', weight: 'strong' };
    for (const phrase of cardNumber) {
      const start = endsWith(phrase);
      if (start < 0) continue;
      const rest = all.slice(0, start).filter((word) => !nameFiller.has(word) && word !== 'cc');
      return rest.length === 0 || rest.some((word) => cardPay.has(word))
        ? { kind: 'card', weight: 'strong' }
        : { kind: 'topic' };
    }
    const without = (...drop: Array<Set<string>>) =>
      all.filter((word) => !drop.some((words) => words.has(word))).join('');
    const forms = [all.join(''), without(nameFiller), without(nameFiller, nameChannel)];
    const is = (phrase: string[]) => forms.includes(phrase.join(''));
    for (const { kind, list } of nameWhole) if (list.some(is)) return { kind, weight: 'strong' };
    const rest = forms[1];
    for (const { kind, list } of nameWeak)
      if (list.some((phrase) => phrase.join('') === rest)) return { kind, weight: 'weak' };
    if (bareCode.has(rest)) return { kind: 'bare-code' };
    return null;
  };

  const codeWasSent = (text: string) => {
    const all = sentences(text);
    // "Enter the 6 digits we sent" has no word for code.
    const code = (sentence?: string[]) =>
      !!sentence && (codeAt(sentence) >= 0 || sentence.some((word) => /^digits?$/.test(word)));
    return all.some(
      (sentence, i) =>
        strongIn(sentence, false).hit === 'code' ||
        (codeAt(sentence) >= 0 && arrives(sentence)) ||
        (code(sentence) && has(sentence, delivered)) ||
        (has(sentence, deliveredApart) && (code(all[i - 1]) || code(all[i + 1])))
    );
  };

  const form = (text: string): boolean => {
    const verdict = label(text);
    if (verdict && 'weight' in verdict) return true;
    const { form: strict } = words;
    const holds = byKind(words.strong, words.labelOnly, strict.holds).flatMap(({ list }) => list);
    const [allow, habit, receive, account, credential] = [
      [...strict.allow, ...words.askedOther],
      strict.question,
      strict.receive,
      strict.account,
      strict.credential,
    ].map(phrases);
    const [degree, login, other, bank, measured, measures] = [
      strict.credentialDegree,
      strict.credentialLogin,
      strict.accountOther,
      strict.accountBank,
      strict.measured,
      strict.measures,
    ].map(set);
    const any = (all: string[], list: Set<string>) => all.some((word) => list.has(word));
    if (whole(text, phrases([...strict.whole.password, ...strict.whole.card]))) return true;
    const every = tokens(text);
    if (has(every, credential) && (any(every, login) || !any(every, degree))) return true;
    if (has(every, account) && (any(every, bank) || !any(every, other))) return true;
    return sentences(text).some((all) => {
      if (habit.some((phrase) => at(all, phrase, 0)) && !asksBelow(text)) return false;
      return holds.some((phrase) => {
        for (let i = find(all, phrase); i >= 0; i = find(all, phrase, i + 1)) {
          const before = all.slice(0, i);
          const about =
            isOther(all, i, i + phrase.length) ||
            // "PWd (mm)", "PW thickness".
            (measured.has(phrase.join(' ')) && any(all, measures)) ||
            before.some((word) => not.has(word)) ||
            has(before, receive) ||
            allow.some((ok) => find(all, ok) >= 0);
          if (!about) return true;
        }
        return false;
      });
    });
  };

  const identity = (text: string) =>
    whole(text, identityList) || /\b(?:user ?name|e-?mail)\b/i.test(text);
  /** The letters of `word` begin words of `all`, in this order: "Posterior wall, diastole". */
  const isShortFor = (word: string, all: string[]) => {
    let next = 0;
    for (const each of all) if (each[0] === word[next]) next += 1;
    return next === word.length;
  };

  return {
    label,
    description,
    name,
    codeWasSent,
    otherSubject: (text) => tokens(text).some((word) => codeOther.has(word) || boxOther.has(word)),
    identity,
    cardRest: (text, all) =>
      [tokens(text), nameTokens(text)].some((said) => has(said, cardRestList)) ||
      (all && whole(text, cardRestWhole)),
    signIn: (text, all) => {
      if (all) return whole(text, signInList);
      const said = tokens(text);
      // "Log in to REDCap", never "Log on and log off times".
      return signInList.some(
        (phrase) =>
          at(said, phrase, 0) &&
          (said.length === phrase.length || signInAfter.has(said[phrase.length]))
      );
    },
    reveal: (text) => {
      const all = tokens(text);
      if (!revealList.some((phrase) => same(all, phrase))) return null;
      return strongIn(all, false).hit === 'password' ? 'password' : 'any';
    },
    bare: (text) => meaning(tokens(text)).join(' '),
    neutral: (text) => meaning(tokens(text)).every((word) => neutralWords.has(word)),
    oneDigit: (text) => {
      const all = tokens(text);
      return (
        all.some(isNumber) &&
        all.some((word) => /^(?:digit|character|code|box)$/.test(word)) &&
        meaning(all).every((word) => neutralWords.has(word))
      );
    },
    blank: (text) => /^(?:x|\P{L})*$/iu.test(text),
    place: (text) => {
      const all = tokens(text);
      return all.some(isNumber) && meaning(all).every((word) => placeWords.has(word));
    },
    needsSign: (text) => whole(text, needsSignList),
    cardNumberHere: (text) => whole(text, cardNumberWhole),
    cardExample: (text) => /^\s*[\dx•*]{4}(?:[\s-]?[\dx•*]{4}){3}\s*$/i.test(text),
    expiry: (text) => whole(text, expiryList),
    paying: (text) => has(tokens(text), payingList),
    proves: (text) => whole(text, provesList),
    account: (text) => identity(text) && !/mail|courriel|correo/i.test(text),
    namesOther: (text) => nameOther.has(nameTokens(text).pop() || ''),
    explains: (text, given) => {
      const all = tokens(text);
      const rest = meaning(all);
      const word = nameTokens(given)
        .filter((each) => !nameFiller.has(each))
        .join('');
      const short = needsSignList.some((phrase) => phrase.join('') === word);
      return (
        (rest.includes(word) && (short || rest.length > 1)) || (short && isShortFor(word, all))
      );
    },
    form,
  };
}

/** What Biorouter's isolated world keeps about a document's protected fields. */
export type ProtectedFieldWorld = {
  /** The verdict for one element, or null when it is an ordinary field (or not a field). */
  check(target: unknown): ProtectedField | null;
  /** Every protected element of the document and its open shadow roots, with its verdict. */
  scan(): { elements: Element[]; fields: ProtectedField[] };
  /** Remember an element as one that has held a password (a node found another way). */
  mark(target: unknown): boolean;
  /** The elements this world remembers, to be marked in another world of the same document. */
  remembered(): Element[];
  /**
   * The same texts without what a protected field of this document holds: a tree row, a link or a
   * heading around a field carries its value in its own name. `near` says which texts belong to
   * something around such a field. The values themselves never leave this function.
   */
  hide(texts: string[], near?: boolean[]): string[];
  /**
   * The same for text read piece by piece: `at` is the element it comes from, so that what stands
   * in the form of such a field is read as beside it.
   */
  hider(): (text: string, at?: Node | null) => string;
};

/**
 * Installs the rule in the world it runs in, once per document, and answers it. Self-contained:
 * embedded in the page with `toString()`, with `protectedWordRule`'s answer passed in.
 *
 * From then on it watches for password inputs, because a "show password" button turns one into a
 * plain text input. It keeps which elements they were, never what they hold, in this isolated
 * world, where the page's own script can neither see nor change it. A new document forgets it all.
 */
export function protectedFieldWorld(
  rule: WordRule,
  view: Window & typeof globalThis = globalThis as unknown as Window & typeof globalThis
): ProtectedFieldWorld {
  const { document } = view;
  const KEY = Symbol.for('biorouter.protectedFields');
  const store = view as unknown as Record<symbol, unknown>;
  const known = store[KEY] as { document: Document; api: ProtectedFieldWorld } | undefined;
  if (known && known.document === document) return known.api;

  type Print = {
    name: string;
    id: string;
    label: string;
    form: WeakRef<Element> | null;
    of: WeakRef<Element> | null;
  };
  const TEXT_TYPES = new Set(['', 'text', 'tel', 'number', 'search', 'password']);
  const DATE_TYPES = new Set(['date', 'time', 'datetime-local', 'month', 'week', 'color', 'range']);
  const NOT_TYPED = new Set(['checkbox', 'radio', 'file', 'button', 'submit', 'reset', 'image']);
  const EDITABLE =
    '[contenteditable]:not([contenteditable="false" i]),[role="textbox"],[role="searchbox"],[role="spinbutton"]';
  // The tokens that say what a field is for, which a page also puts on an element of its own.
  const NAMED =
    '[autocomplete~="one-time-code" i],[autocomplete~="current-password" i],[autocomplete*="cc-" i]';
  const FIELDS = `input,textarea,select,${EDITABLE},:is(${NAMED}):not(form)`;
  const TEXT_FIELDS =
    'input:not([type=hidden]):not([type=checkbox]):not([type=radio]):not([type=button]):not([type=submit]):not([type=reset]):not([type=image]):not([type=file]),textarea';
  const marked = new WeakMap<Element, 'password' | 'masked'>();
  const passwords: Array<WeakRef<Element>> = [];
  const prints: Print[] = [];
  const observed = new WeakSet<Node>();
  /** Protected fields asked about one by one: a scan does not reach into a closed shadow root. */
  const asked: Array<WeakRef<Element>> = [];
  /** Password inputs taken out of the page in the last two seconds. */
  type Gone = {
    el: Element;
    from: Node;
    /** It was the only text box in what was taken out. */
    alone: boolean;
    at: number;
  };
  let gone: Gone[] = [];

  const attr = (el: Element, name: string) => el.getAttribute(name) || '';
  const typeOf = (el: Element) =>
    el.localName === 'input' ? attr(el, 'type').trim().toLowerCase() : '';
  const isPassword = (el: Element) => el.localName === 'input' && typeOf(el) === 'password';
  const tokensIn = (el: Element | null | undefined) =>
    el ? attr(el, 'autocomplete').toLowerCase().split(/\s+/).filter(Boolean) : [];
  /** Its own tokens, and the ones on the component that holds it. */
  const tokensOf = (el: Element) => {
    const root = el.getRootNode() as ShadowRoot;
    return [
      ...tokensIn(el),
      ...tokensIn(el.parentElement && el.parentElement.closest(`:is(${NAMED}):not(form)`)),
      ...tokensIn(root && root.host),
    ];
  };
  const squeeze = (text: string) => text.replace(/\s+/g, ' ').trim();
  const isTextField = (el: Element) => {
    if (el.localName === 'textarea') return true;
    if (el.localName !== 'input') return false;
    const type = typeOf(el);
    return !NOT_TYPED.has(type) && !DATE_TYPES.has(type) && type !== 'hidden';
  };
  /** The parent across a shadow root. */
  const up = (node: Node): Element | null => {
    const parent = node.parentNode as (Node & { host?: Element }) | null;
    if (!parent) return null;
    if (parent.nodeType === 1) return parent as Element;
    return parent.nodeType === 11 ? parent.host || null : null;
  };

  /** Words of a node without the controls inside it; stops at `max` characters. */
  const textOf = (node: Node | null, max = 300): string => {
    let out = '';
    const visit = (at: Node) => {
      if (out.length >= max) return;
      if (at.nodeType === 3) {
        out += ` ${(at as Text).data.slice(0, max)}`;
        return;
      }
      if (at.nodeType !== 1) return;
      const el = at as Element;
      if (
        /^(script|style|template|noscript|select|textarea|button|input|svg|datalist)$/.test(
          el.localName
        ) ||
        el.hasAttribute('contenteditable')
      )
        return;
      for (let child = el.firstChild; child; child = child.nextSibling) visit(child);
      if (/^(p|div|li|tr|h[1-6]|label|legend|br|section)$/.test(el.localName)) out += '\n';
    };
    if (node) visit(node);
    return out
      .slice(0, max)
      .replace(/[^\S\n]+/g, ' ')
      .replace(/\s*\n\s*/g, '\n')
      .trim();
  };

  /** `<label for>` of one root, read once per question: `el.labels` walks the page each time. */
  type Look = {
    words: Map<Element, Words>;
    labels: Map<Node, Map<string, Element[]>>;
    cards: Map<Node, boolean>;
    payments: Map<Node, boolean>;
    sent: Map<Node, boolean>;
    forms: Map<Node, SignIn>;
  };
  /** Whether the form signs a person in; `lone` when its one password box is only a token. */
  type SignIn = {
    yes: boolean;
    passwords: number;
    lone: boolean;
    /** How many of its text boxes carry `new-password`. */
    tokens: number;
    /** It has something of an account: a user name, a password box, a button that signs in. */
    account: boolean;
    /** A form of a few boxes whose button checks who a person is: "Verify". */
    proves: boolean;
  };
  const newLook = (): Look => ({
    words: new Map(),
    labels: new Map(),
    cards: new Map(),
    payments: new Map(),
    sent: new Map(),
    forms: new Map(),
  });

  const labelsFor = (el: Element, look: Look): Element[] => {
    const root = el.getRootNode() as Document | ShadowRoot;
    let table = look.labels.get(root);
    if (!table) {
      table = new Map();
      if (typeof root.querySelectorAll === 'function') {
        for (const label of root.querySelectorAll('label[for]')) {
          const id = attr(label, 'for');
          const list = table.get(id);
          if (list) list.push(label);
          else table.set(id, [label]);
        }
      }
      look.labels.set(root, table);
    }
    const out = el.id ? [...(table.get(el.id) || [])] : [];
    const around = el.closest('label');
    if (around && !out.includes(around)) out.push(around);
    return out;
  };

  const byIds = (el: Element, ids: string) => {
    const root = el.getRootNode() as Document | ShadowRoot;
    if (!ids || typeof root.getElementById !== 'function') return '';
    return ids
      .split(/\s+/)
      .slice(0, 8)
      .map((id) => (id ? textOf(root.getElementById(id)) : ''))
      .filter(Boolean)
      .join('\n');
  };

  /** The words beside a field that has no label of its own: its table row, or what is before it. */
  const besideIt = (el: Element): string => {
    const cell = el.closest('td,th');
    if (cell) {
      for (let at = cell.previousElementSibling; at; at = at.previousElementSibling) {
        if (at.querySelector(FIELDS)) break;
        const text = textOf(at);
        if (text) return text;
      }
    }
    let node: Element = el;
    for (let level = 0; level < 4; level += 1) {
      for (let at = node.previousSibling; at; at = at.previousSibling) {
        if (at.nodeType === 1) {
          const other = at as Element;
          if (other.matches(FIELDS) || other.querySelector(FIELDS)) return '';
        }
        const text = textOf(at);
        if (text) return text.length > 160 ? '' : text;
      }
      const parent = up(node);
      if (!parent || /^(body|form|td|th|fieldset|table|main|html)$/.test(parent.localName))
        return '';
      if (parent.querySelectorAll(TEXT_FIELDS).length > 1) return '';
      node = parent;
    }
    return '';
  };

  type Words = {
    /** Everything a person reads as the field's name, best first. */
    visible: string[];
    description: string;
    names: string[];
  };
  const wordsOf = (el: Element, look: Look): Words => {
    const seen = look.words.get(el);
    if (seen) return seen;
    const visible: string[] = [];
    const add = (text: string) => {
      const clean = text.trim();
      if (clean && !visible.includes(clean)) visible.push(clean);
    };
    for (const label of labelsFor(el, look)) add(textOf(label));
    add(byIds(el, attr(el, 'aria-labelledby')));
    add(squeeze(attr(el, 'aria-label')));
    if (visible.length === 0) {
      // A web component often keeps its label on the element that holds the shadow root.
      const root = el.getRootNode() as ShadowRoot;
      const host = root && root.host;
      if (host) {
        add(squeeze(attr(host, 'aria-label') || attr(host, 'label')));
        if (visible.length === 0) for (const label of labelsFor(host, look)) add(textOf(label));
        if (visible.length === 0) add(besideIt(host));
      }
    }
    if (visible.length === 0) add(besideIt(el));
    for (const name of ['placeholder', 'aria-placeholder', 'data-placeholder', 'title'])
      add(squeeze(attr(el, name)));
    const names = [attr(el, 'name'), attr(el, 'id')];
    const root = el.getRootNode() as ShadowRoot;
    if (root && root.host) names.push(attr(root.host, 'name'));
    const out = {
      visible,
      description: byIds(el, attr(el, 'aria-describedby')),
      names: names.filter(Boolean),
    };
    look.words.set(el, out);
    return out;
  };
  const labelOf = (el: Element, look: Look) =>
    squeeze(wordsOf(el, look).visible[0] || '').toLowerCase();

  /** The form a field belongs to, else its dialog, else the nearest box that holds a button. */
  const scopeOf = (el: Element): Element => {
    const own = (el as HTMLInputElement).form;
    if (own) return own;
    for (let at: Element | null = el; at; at = up(at)) {
      const near = at.closest('form,[role="form"],dialog,[role="dialog"]');
      if (near) return near;
      const root = at.getRootNode() as ShadowRoot;
      if (!root || !root.host) break;
      at = root.host;
    }
    let node = up(el);
    for (let level = 0; node && level < 8; level += 1) {
      if (node.querySelector('button,input[type=submit],[role="button"]')) return node;
      node = up(node);
    }
    return document.body || document.documentElement;
  };

  const isShown = (el: Element) => {
    const box = el.getBoundingClientRect();
    return (
      el.isConnected &&
      (box.width > 0 || box.height > 0) &&
      view.getComputedStyle(el).visibility !== 'hidden'
    );
  };
  const formOf = (el: Element) => (el as HTMLInputElement).form || null;

  /** A password field this one replaced: same name, id or label, and the first one is gone. */
  const replacesPassword = (el: Element, look: Look): boolean => {
    if (prints.length === 0 || !isTextField(el)) return false;
    const label = labelOf(el, look);
    const form = formOf(el);
    return prints.some((print) => {
      const was = print.of && print.of.deref();
      const home = print.form && print.form.deref();
      if (was === el) return true;
      if (was && isPassword(was) && isShown(was)) return false;
      if (home && home.isConnected && home !== form) return false;
      if (print.label && label && print.label !== label) return false;
      return (
        (print.name !== '' && print.name === attr(el, 'name')) ||
        (print.id !== '' && print.id === el.id) ||
        (print.label !== '' && print.label === label)
      );
    });
  };

  const valueOf = (el: Element) => (el as HTMLInputElement).value || '';
  /** `el` has a label of its own, which is not the one the password box had. */
  const isNamedApart = (el: Element, was: Element, look: Look) => {
    const label = labelOf(el, look);
    if (label === '') return false;
    const print = prints.find((each) => each.of && each.of.deref() === was);
    return label !== (print ? print.label : labelOf(was, look));
  };
  /** Both are in one small box that holds no other text box. */
  const inOneBox = (a: Element, b: Element) => {
    let box = up(a);
    for (let level = 0; box && level < 4 && !box.contains(b); level += 1) box = up(box);
    return !!box && box.contains(b) && box.querySelectorAll(TEXT_FIELDS).length === 2;
  };
  /**
   * The second half of a "show password" pair: a text box that holds the same text as a password
   * box, or that stands in its place while it is hidden. Only whether they match is known.
   */
  const showsPassword = (el: Element, look: Look): boolean => {
    if (passwords.length === 0 || !isTextField(el)) return false;
    const mine = valueOf(el);
    return passwords.some((each) => {
      const was = each.deref();
      if (!was || was === el) return false;
      const same = mine !== '' && mine === valueOf(was);
      if (same && mine.length >= 6) return true;
      const swapped = was.isConnected && !isShown(was) && isShown(el);
      return (same || swapped) && inOneBox(el, was) && !isNamedApart(el, was, look);
    });
  };

  /** Remember a field. `print` keeps its name and label too, so only for a real password box. */
  const markAs = (el: Element, how: 'password' | 'masked', print = how === 'password') => {
    if (marked.get(el) === 'password' || (how === 'masked' && marked.has(el))) return;
    marked.set(el, how);
    if (how !== 'password' || passwords.length >= 400) return;
    passwords.push(new WeakRef(el));
    if (!print || prints.length >= 200) return;
    const form = formOf(el);
    prints.push({
      name: attr(el, 'name'),
      id: el.id,
      label: labelOf(el, newLook()),
      form: form ? new WeakRef<Element>(form) : null,
      of: new WeakRef(el),
    });
  };
  /**
   * A password box the page now uses for its next question: the same element, emptied, with another
   * name, id and label (React keeps the element of the step before). It holds nothing of the
   * password, so it is judged like any box from here on. One that kept its text, or anything it is
   * called by, is the same box shown as text. The print stays, for a box drawn later under the old
   * name.
   */
  const isReused = (el: Element): boolean => {
    const print = prints.find((each) => each.of && each.of.deref() === el);
    if (!print || isPassword(el) || valueOf(el) !== '') return false;
    const label = labelOf(el, newLook());
    const pairs = [
      [print.name, attr(el, 'name')],
      [print.id, el.id],
    ];
    if (label === '' || label === print.label) return false;
    // A box that never had a name can only be told by its id, and the other way round.
    if (pairs.some(([was, is]) => was !== '' && was === is)) return false;
    if (pairs.every(([was, is]) => was === is)) return false;
    print.of = null;
    marked.delete(el);
    const i = passwords.findIndex((each) => each.deref() === el);
    if (i >= 0) passwords.splice(i, 1);
    return true;
  };
  const markWithin = (node: Node) => {
    if (node.nodeType !== 1 && node.nodeType !== 11 && node.nodeType !== 9) return;
    const root = node as Element;
    if (node.nodeType === 1 && isPassword(root)) markAs(root, 'password');
    for (const el of root.querySelectorAll('input')) if (isPassword(el)) markAs(el, 'password');
  };

  /** The text boxes of an element, itself included, in the order they stand. */
  const boxesIn = (el: Element) => [el, ...el.querySelectorAll(TEXT_FIELDS)].filter(isTextField);
  /**
   * A new text box is the old password box when it came with the same text, or when it was put
   * where that one was, with no label of its own that says otherwise. A box that only came soon
   * after ("Reason for change", once the signature dialog closed) is a new question.
   */
  const takesPlace = (el: Element, alone: boolean, into: Node, was: Gone, look: Look) => {
    if (valueOf(el) !== '' && valueOf(el) === valueOf(was.el)) return true;
    if (!alone || !was.alone || into !== was.from || isNamedApart(el, was.el, look)) return false;
    const [before, now] = [attr(was.el, 'name'), attr(el, 'name')];
    return before === '' || now === '' || before === now || el.parentNode === into;
  };
  const keepsGone = (now: number) => gone.filter((each) => now - each.at < 2000);

  const onChange = (records: MutationRecord[]) => {
    const now = performance.now();
    gone = keepsGone(now);
    // By the time a change is reported the page has made all of it: label, name, text.
    const freed = new Set<Element>();
    for (const record of records) {
      if (record.type === 'attributes') {
        const el = record.target as Element;
        if (isPassword(el)) markAs(el, 'password');
        else if (
          el.localName === 'input' &&
          (record.oldValue || '').trim().toLowerCase() === 'password' &&
          !freed.has(el)
        ) {
          if (isReused(el)) freed.add(el);
          else markAs(el, 'password');
        }
        continue;
      }
      for (const node of record.addedNodes) {
        markWithin(node);
        if (node.nodeType === 1) watchRootsIn(node as Element);
      }
      for (const node of record.removedNodes) {
        if (node.nodeType !== 1) continue;
        const boxes = boxesIn(node as Element);
        for (const el of boxes) {
          if (!isPassword(el) && marked.get(el) !== 'password') continue;
          markAs(el, 'password');
          if (!el.isConnected)
            gone.push({ el, from: record.target, alone: boxes.length === 1, at: now });
        }
      }
    }
    if (gone.length === 0) return;
    // Held for these two seconds only.
    view.setTimeout(() => {
      gone = keepsGone(performance.now());
    }, 2100);
    const look = newLook();
    const held = gone.filter((was) => valueOf(was.el).length >= 6);
    for (const el of held.length > 0 ? document.querySelectorAll(TEXT_FIELDS) : [])
      if (held.some((was) => valueOf(el) === valueOf(was.el))) markAs(el, 'password', false);
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node.nodeType !== 1 || !node.isConnected) continue;
        const boxes = boxesIn(node as Element);
        for (const el of boxes) {
          if (marked.get(el) === 'password') continue;
          if (gone.some((was) => takesPlace(el, boxes.length === 1, record.target, was, look)))
            markAs(el, 'password', false);
        }
      }
    }
  };
  const observer = new view.MutationObserver(onChange);
  const watch = (root: Node) => {
    if (observed.has(root)) return;
    observed.add(root);
    observer.observe(root, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ['type'],
      attributeOldValue: true,
    });
    markWithin(root);
  };
  const watchRootsIn = (el: Element) => {
    for (const each of [el, ...el.querySelectorAll('*')]) {
      if (!each.shadowRoot) continue;
      watch(each.shadowRoot);
      for (const child of each.shadowRoot.children) watchRootsIn(child);
    }
  };
  /** Every root script can reach. A closed shadow root is reached by its own nodes only. */
  const roots = (): Array<Document | ShadowRoot> => {
    const out: Array<Document | ShadowRoot> = [document];
    for (let i = 0; i < out.length; i += 1) {
      watch(out[i]);
      for (const el of out[i].querySelectorAll('*')) if (el.shadowRoot) out.push(el.shadowRoot);
    }
    return out;
  };

  const BUTTONS = 'button,input[type=submit],input[type=button],[role="button"]';
  const buttonText = (el: Element) =>
    el.localName === 'input'
      ? attr(el, 'value')
      : attr(el, 'aria-label') || squeeze(el.textContent || '').slice(0, 80);
  const signInForm = (scope: Element, look: Look): SignIn => {
    const seen = look.forms.get(scope);
    if (seen) return seen;
    const fields = [...scope.querySelectorAll(TEXT_FIELDS)].slice(0, 400);
    const passwords = fields.filter((el) => isPassword(el) || marked.get(el) === 'password').length;
    const buttons = [...scope.querySelectorAll(BUTTONS)].slice(0, 60);
    const pressed = buttons.map(buttonText);
    let yes = pressed.some((text) => rule.signIn(text, true));
    if (!yes) {
      const headings = [
        ...scope.querySelectorAll('h1,h2,h3,h4,h5,h6,legend,[role="heading"]'),
      ].slice(0, 20);
      yes = fields.length <= 12 && headings.some((el) => rule.signIn(textOf(el, 80), false));
    }
    const tokens = fields.filter((el) => tokensOf(el).includes('new-password')).length;
    const visible = fields.flatMap((el) => wordsOf(el, look).visible);
    const lone = yes && passwords === 0 && tokens === 1 && visible.some(rule.identity);
    const checks = pressed.some(rule.proves);
    const account = yes || passwords > 0 || checks || visible.some(rule.account);
    const proves = checks && fields.length <= 3;
    const out = { yes, passwords, lone, tokens, account, proves };
    look.forms.set(scope, out);
    return out;
  };

  const EYE =
    /(?:^|[\s_-])(?:fa|bi|mdi|ti|ri|pi|icon|lucide|anticon|ion|ph)-eye(?:$|[\s_-])|(?:^|[\s_-])eye-?(?:slash|off|invisible)(?:$|[\s_-])/i;
  /** A control named for a password by the page's own code: `toggle-password`, `wp-hide-pw`. */
  const TOGGLE = new RegExp(
    '(?:toggle|show|hide|reveal|unmask)[_-]*(?:password|passwd|(?:pass|pswd|pwd|pw)(?![a-z]))' +
      '|password[_-]*(?:toggle|visibility)|(?:^|[^a-z])(?:pass|pswd|pwd|pw)[_-]+(?:toggle|show|hide|reveal|visib)'
  );
  const isToggle = (el: Element) =>
    TOGGLE.test(
      `${attr(el, 'class')} ${el.id}`.replace(/([a-z\d])([A-Z])/g, '$1-$2').toLowerCase()
    );
  /** A person can press it. A click handler cannot be seen, but the pointer over it can. */
  const isPressed = (el: Element) =>
    el.matches(
      'button,a,summary,[role="button"],[role="switch"],[role="link"],[onclick],[tabindex]'
    ) ||
    (el.localName === 'label' && !!el.querySelector('input[type=checkbox]')) ||
    view.getComputedStyle(el).cursor === 'pointer';
  /**
   * A show or hide control in the small box that holds this field and no other. Beside a field
   * with a label of its own it must be about the field: it names the password, or it is an eye to
   * press. A "Show" link can fold a section, and an eye clinic decorates its forms with eyes.
   */
  const besideReveal = (el: Element, labelled: boolean): boolean => {
    let box = up(el);
    for (let level = 0; box && level < 3; level += 1) {
      if (/^(body|form|html|table|tr)$/.test(box.localName)) return false;
      if (box.querySelectorAll(TEXT_FIELDS).length > 1) return false;
      const near = [
        ...box.querySelectorAll(
          'button,[role="button"],[role="switch"],a,label,i,svg,span,input[type=checkbox]'
        ),
      ];
      for (const other of near.slice(0, 40)) {
        if (other === el || other.contains(el)) continue;
        const words = [
          attr(other, 'aria-label') || attr(other, 'title') || textOf(other, 60),
          other.localName === 'button' ? squeeze(other.textContent || '').slice(0, 60) : '',
        ].filter(Boolean);
        const said = words.map(rule.reveal);
        const look = attr(other, 'class');
        if (isToggle(other)) return true;
        if (!labelled) {
          if (said.some(Boolean) || EYE.test(look)) return true;
          continue;
        }
        if (!isPressed(other)) continue;
        if (said.includes('password')) return true;
        if (said.some(Boolean) && el.id !== '' && attr(other, 'aria-controls') === el.id)
          return true;
        const eye =
          EYE.test(look) ||
          [...other.querySelectorAll('i,svg,span')].some((icon) => EYE.test(attr(icon, 'class')));
        // "View scan" has an eye too.
        if (eye && (words.length === 0 || said.some(Boolean))) return true;
      }
      box = up(box);
    }
    return false;
  };

  /** What stands right above an element: the few lines before it, at the first level with any. */
  const textAbove = (el: Element): string => {
    let node: Element | null = el;
    for (let level = 0; node && level < 3; level += 1) {
      const lines: string[] = [];
      for (let at = node.previousElementSibling; at; at = at.previousElementSibling) {
        const text = lines.length < 3 ? textOf(at, 300) : '';
        if (text) lines.unshift(text);
      }
      if (lines.length > 0) return lines.join('\n');
      node = up(node);
    }
    return '';
  };
  const headingOver = (group: Element): string => {
    let first = '';
    let node: Element | null = group;
    for (let level = 0; node && level < 5; level += 1) {
      const own = node.querySelector('legend,h1,h2,h3,h4,h5,h6');
      const said =
        byIds(node, attr(node, 'aria-labelledby')) ||
        squeeze(attr(node, 'aria-label')) ||
        (own ? textOf(own) : '') ||
        textOf(node, 200);
      const around = [said];
      for (let at = node.previousElementSibling; at; at = at.previousElementSibling)
        around.push(textOf(at, 200));
      for (const text of around) {
        // "Digit 1", "Enter the 6 digits": the words above may say which.
        if (text && rule.bare(text) !== '') return text;
        first = first || text;
      }
      node = up(node);
    }
    return first;
  };
  /** Boxes of one character each: a code typed digit by digit, unless they are named otherwise. */
  const splitBoxes = (el: Element, look: Look): boolean => {
    const one = (box: Element) =>
      box.localName === 'input' &&
      isTextField(box) &&
      (attr(box, 'maxlength') === '1' || wordsOf(box, look).visible.some(rule.oneDigit));
    if (!one(el)) return false;
    let group = up(el);
    let boxes: Element[] = [];
    for (let level = 0; group && level < 4; level += 1) {
      const all = [...group.querySelectorAll(TEXT_FIELDS)];
      if (all.length > 24 || all.some((box) => !one(box))) break;
      boxes = all;
      if (boxes.length >= 4) break;
      group = up(group);
    }
    if (!group || boxes.length < 4) return false;
    if (boxes.some((box) => tokensOf(box).includes('one-time-code'))) return true;
    const own = boxes.map((box) => wordsOf(box, look).visible[0] || '');
    if (own.some((text) => rule.codeWasSent(text) || isCode(rule.label(text)))) return true;
    const named = boxes.flatMap((box) => wordsOf(box, look).names.map(rule.name));
    if (named.some(isCode)) return true;
    const said = headingOver(group);
    const verdict = rule.label(said);
    if (isCode(verdict) || verdict?.kind === 'bare-code' || rule.codeWasSent(said)) return true;
    // "Participant code", "Date of birth": boxes with a subject of their own.
    if (rule.otherSubject(said)) return false;
    if (named.some((name) => name?.kind === 'bare-code')) return true;
    if (rule.codeWasSent(textOf(scopeOf(el), 1200))) return true;
    const meant = rule.bare(said);
    // Nothing names the boxes: treat them as the code they look like.
    return meant === '' || /\bverif|\bauthenticat|^check (?:e|phone|messages|inbox)/.test(meant);
  };
  const isCode = (verdict: WordVerdict | null) =>
    verdict !== null &&
    'weight' in verdict &&
    (verdict.kind === 'code' || verdict.kind === 'password');

  const isMasked = (el: Element): boolean => {
    const style = view.getComputedStyle(el) as CSSStyleDeclaration & {
      webkitTextSecurity?: string;
    };
    const security =
      style.webkitTextSecurity || style.getPropertyValue('-webkit-text-security') || 'none';
    return (
      (security !== 'none' && security !== '') || /text-security/i.test(style.fontFamily || '')
    );
  };

  /** The boxes of one form that hold a card's number, code or expiry, by their own words. */
  const takesPayment = (scope: Element, look: Look): boolean => {
    const seen = look.payments.get(scope);
    if (seen !== undefined) return seen;
    let [sure, code, expiry] = [false, false, false];
    for (const el of [...scope.querySelectorAll(`${TEXT_FIELDS},select`)].slice(0, 200)) {
      const { visible, names } = wordsOf(el, look);
      sure = sure || tokensOf(el).some((token) => token.startsWith('cc-'));
      const verdicts = visible.map(rule.label);
      if (!verdicts.some((verdict) => verdict?.kind === 'topic'))
        verdicts.push(...names.map(rule.name));
      for (const verdict of verdicts) {
        if (verdict?.kind !== 'card') continue;
        if (verdict.weight === 'strong') sure = true;
        else code = true;
      }
      expiry = expiry || visible.some(rule.expiry);
    }
    // "CVC" and an expiry date are also about a catheter and its box: it takes two of these signs.
    const paying = () =>
      [
        textAbove(scope),
        ...[...scope.querySelectorAll('h1,h2,h3,h4,h5,h6,legend,[role="heading"]')]
          .slice(0, 20)
          .map((el) => textOf(el, 80)),
        ...[...scope.querySelectorAll(BUTTONS)].slice(0, 60).map(buttonText),
      ].some(rule.paying);
    const found = sure || (code && expiry) || ((code || expiry) && paying());
    look.payments.set(scope, found);
    return found;
  };
  /** The form or what stands above it says that a code was sent. */
  const saysCodeWasSent = (scope: Element, look: Look): boolean => {
    let found = look.sent.get(scope);
    if (found === undefined) {
      found = rule.codeWasSent([textOf(scope, 1200), textAbove(scope)].join('\n'));
      look.sent.set(scope, found);
    }
    return found;
  };
  /**
   * What a box with no words of its own, or only its place ("Digits group 1 of 4"), takes from the
   * boxes it stands with: the name of their group, or the label of the first one in the row.
   */
  const sharedWord = (el: Element, look: Look): Found | null => {
    const named = (texts: string[]) => {
      for (const text of texts) {
        const verdict = text ? rule.label(text) : null;
        if (verdict && 'weight' in verdict && !rule.needsSign(text)) return verdict.kind;
      }
      return null;
    };
    let group = up(el);
    for (let level = 0; group && level < 5; level += 1) {
      if (/^(form|body|html)$/.test(group.localName)) break;
      const legend = group.localName === 'fieldset' ? group.querySelector('legend') : null;
      const kind = named([
        byIds(group, attr(group, 'aria-labelledby')),
        squeeze(attr(group, 'aria-label')),
        legend ? textOf(legend) : '',
      ]);
      if (kind) return { kind, reason: 'says' };
      group = up(group);
    }
    if (wordsOf(el, look).visible.length > 0) return null;
    let row = up(el);
    for (let level = 0; row && level < 3; level += 1) {
      const boxes = [...row.querySelectorAll(TEXT_FIELDS)];
      if (boxes.length > 8) return null;
      for (let i = boxes.indexOf(el) - 1; i >= 0; i -= 1) {
        const { visible } = wordsOf(boxes[i], look);
        if (visible.length === 0) continue;
        const kind = named(visible);
        return kind === 'card' || kind === 'code' ? { kind, reason: 'says' } : null;
      }
      if (/^(form|body|html|fieldset|table)$/.test(row.localName)) return null;
      row = up(row);
    }
    return null;
  };

  type Found = { kind: ProtectedKind; reason: ProtectedReason };
  const says = (el: Element, look: Look): Found | null => {
    const said = wordsOf(el, look);
    const labels = said.visible.map(rule.label);
    const hit = labels.find(
      (verdict) => verdict && 'weight' in verdict && verdict.weight === 'strong'
    );
    if (hit && 'weight' in hit) return { kind: hit.kind, reason: 'says' };
    const about = rule.description(said.description);
    if (about && 'weight' in about) return { kind: about.kind, reason: 'says' };
    const names = said.names.map(rule.name);
    if (!labels.some((verdict) => verdict?.kind === 'topic')) {
      const named = names.find(
        (verdict) => verdict && 'weight' in verdict && verdict.weight === 'strong'
      );
      if (named && 'weight' in named) return { kind: named.kind, reason: 'says' };
    }
    if (!tokensOf(el).includes('postal-code')) {
      const weak = labels.find((verdict, i) => {
        if (!verdict || !('weight' in verdict)) return false;
        if (!rule.needsSign(said.visible[i])) return true;
        // "PWd" is a wall of the heart, "CVC" a line and "MFA" a scan until the form says more.
        const scope = scopeOf(el);
        if (verdict.kind === 'card') return takesPayment(scope, look);
        return signInForm(scope, look).account || saysCodeWasSent(scope, look);
      });
      if (weak && 'weight' in weak) return { kind: weak.kind, reason: 'says' };
      // A label that says nothing ("Enter the code") leaves the word to the name: `otc`.
      if (said.visible.every(rule.neutral)) {
        const named = names.find((verdict) => verdict && 'weight' in verdict);
        if (named && 'weight' in named) return { kind: named.kind, reason: 'says' };
      }
    }
    const scope = scopeOf(el);
    // "We emailed a code to you" often stands above the form.
    const sent = () => rule.codeWasSent(said.description) || saysCodeWasSent(scope, look);
    if (labels.some((verdict) => verdict?.kind === 'bare-code'))
      return sent() || signInForm(scope, look).proves ? { kind: 'code', reason: 'says' } : null;
    if (
      said.visible.some(
        (text, i) => rule.cardExample(text) || (i === 0 && rule.cardNumberHere(text))
      ) &&
      takesPayment(scope, look)
    )
      return { kind: 'card', reason: 'beside-card' };
    // A box that says nothing of its own ("", "123456", "Enter it here", "Digit 2") is what the
    // words around it ask for.
    if (el.localName !== 'input' || typeOf(el) === 'search') return null;
    const quiet = said.visible.every((text) => rule.neutral(text) || rule.blank(text));
    if (!quiet && !said.visible.every(rule.place)) return null;
    if (said.names.some(rule.namesOther)) return null;
    const shared = sharedWord(el, look);
    if (shared) return shared;
    // In a long form a box without words is one of its questions, whatever else the page says.
    if (!quiet || !sent() || scope.querySelectorAll(TEXT_FIELDS).length > 12) return null;
    const over = headingOver(el);
    // "Participant code", "Year of birth": boxes with a subject of their own.
    return rule.codeWasSent(over) || !rule.otherSubject(over)
      ? { kind: 'code', reason: 'says' }
      : null;
  };

  /** A protected card number or CVV in this form. */
  const holdsCard = (scope: Element, look: Look): boolean => {
    const seen = look.cards.get(scope);
    if (seen !== undefined) return seen;
    look.cards.set(scope, false);
    const found = [...scope.querySelectorAll(TEXT_FIELDS)].slice(0, 200).some((el) => {
      if (tokensOf(el).some((token) => token.startsWith('cc-'))) return true;
      if (!TEXT_TYPES.has(typeOf(el))) return false;
      return says(el, look)?.kind === 'card';
    });
    look.cards.set(scope, found);
    return found;
  };

  /** A user name or an email box that carries the password's token beside the real one. */
  const isIdentityBeside = (el: Element, look: Look) =>
    wordsOf(el, look).visible.some(rule.identity) &&
    [...scopeOf(el).querySelectorAll('input')].some(
      (other) => other !== el && (isPassword(other) || marked.get(other) === 'password')
    );

  const judge = (el: Element, look: Look): Found | null => {
    const tag = el.localName;
    const type = typeOf(el);
    const control = tag === 'input' || tag === 'textarea' || tag === 'select';
    if (type === 'hidden' || NOT_TYPED.has(type)) return null;
    // 1. Hard facts.
    if (isPassword(el)) {
      markAs(el, 'password');
      return { kind: 'password', reason: 'password-input' };
    }
    if (marked.get(el) === 'password') return { kind: 'password', reason: 'was-password' };
    const autocomplete = tokensOf(el);
    if (autocomplete.includes('one-time-code'))
      return { kind: 'code', reason: 'autocomplete-code' };
    if (autocomplete.some((token) => /^cc-[a-z]/.test(token)))
      return { kind: 'card', reason: 'autocomplete-card' };
    if (
      autocomplete.includes('current-password') &&
      tag !== 'select' &&
      !isIdentityBeside(el, look)
    )
      return { kind: 'password', reason: 'autocomplete-password' };
    if (tag !== 'select' && (marked.has(el) || isMasked(el))) {
      markAs(el, 'masked');
      return { kind: 'masked', reason: 'masked-text' };
    }
    if (replacesPassword(el, look) || showsPassword(el, look)) {
      markAs(el, 'password', false);
      return { kind: 'password', reason: 'was-password' };
    }
    // Label rules never apply to dates, colours, sliders, email and web addresses.
    if (tag === 'input' && !TEXT_TYPES.has(type) && type !== 'month') {
      if (DATE_TYPES.has(type) || type === 'email' || type === 'url') return null;
    }
    // An editable box is called by its words like any other; an element with only a token is not.
    if (!control) return el.matches(EDITABLE) ? says(el, look) : null;
    // 2 and 3. What the field is called. A drop-down holds no secret but a card's expiry.
    if (tag !== 'select' && type !== 'month') {
      const found = says(el, look);
      if (found) return found;
      // 4. One character a box.
      if (splitBoxes(el, look)) return { kind: 'code', reason: 'split-code' };
    }
    const said = wordsOf(el, look);
    const plain = said.visible.every(rule.neutral);
    if (
      (said.visible.some((text) => rule.cardRest(text, true)) ||
        said.names.some((text) => rule.cardRest(text, plain))) &&
      holdsCard(scopeOf(el), look)
    )
      return { kind: 'card', reason: 'beside-card' };
    // 5. `new-password`, which proves nothing alone.
    if (tag === 'select' || type === 'month' || !autocomplete.includes('new-password')) return null;
    if (said.visible.some(rule.identity)) return null;
    const labelled = said.visible.length > 0;
    if (besideReveal(el, labelled)) return { kind: 'password', reason: 'sign-in' };
    const form = signInForm(scopeOf(el), look);
    // A label in a language the words do not have leaves the page's own name for it: `pass1`. A
    // form that puts the token on all its boxes is a data form, where `pwd` can be a measurement.
    const topic = said.visible.some((text) => rule.label(text)?.kind === 'topic');
    const named = said.names.some(
      (name) =>
        rule.name(name)?.kind === 'password' &&
        !said.visible.some((text) => rule.explains(text, name)) &&
        (form.tokens < 4 || !rule.needsSign(name.replace(/[\d_-]+$/, '')))
    );
    if (named && !topic) return { kind: 'password', reason: 'sign-in' };
    // A labelled box in such a form is one of its other questions, unless it is the only one.
    if (!(labelled ? form.lone : form.yes)) return null;
    return { kind: 'password', reason: 'sign-in' };
  };

  const elementOf = (target: unknown): Element | null => {
    const node = target as Node | null;
    if (!node || typeof node.nodeType !== 'number') return null;
    return node.nodeType === 1 ? (node as Element) : up(node);
  };
  const emptyOf = (el: Element) =>
    el.localName === 'input' || el.localName === 'textarea' || el.localName === 'select'
      ? (el as HTMLInputElement).value === ''
      : (el.textContent || '').trim() === '';
  const answer = (el: Element, found: Found): ProtectedField => ({ ...found, empty: emptyOf(el) });

  /** Where words count as beside a field: its form or dialog, else the few boxes around it. */
  const besideOf = (el: Element): { small: Element; all: Element } => {
    let small = el;
    for (let level = 0; level < 3; level += 1) {
      const next = up(small);
      if (!next || /^(form|body|html|table|tbody|main)$/.test(next.localName)) break;
      small = next;
    }
    const scope = scopeOf(el);
    return { small, all: /^(body|html)$/.test(scope.localName) ? small : scope };
  };
  /**
   * Leaves what the protected fields hold now out of a text. A value that no ordinary text has is
   * left out everywhere. A short one, or a plain word, only where the text asks for it or stands
   * beside the field: elsewhere it says nothing, and leaving it out would say that it is the one.
   */
  const hiding = (): ((text: string, near?: boolean, at?: Node | null) => string) => {
    const held = new Set<string>();
    const fields = api.scan().elements;
    for (const each of asked) {
      const el = each.deref();
      if (el && el.isConnected && !fields.includes(el)) fields.push(el);
    }
    const places: Array<{ value: string; all: Element }> = [];
    /** Words beside a field that are, or hold, what is in it. */
    const beside = new Set<string>();
    for (const el of fields) {
      const own = el.matches('input,textarea,select') ? valueOf(el) : el.textContent || '';
      const value = squeeze(own);
      if (!value) continue;
      held.add(value);
      const { small, all } = besideOf(el);
      places.push({ value, all });
      const note = (text: string, by: Element) => {
        const said = squeeze(text.slice(0, 400));
        if (said.length > 300 || !said.includes(value)) return;
        if (value.length >= 4 || (said === value && (value.length === 3 || small.contains(by))))
          beside.add(said);
      };
      const walker = document.createTreeWalker(all, 5);
      for (
        let i = 0, node = walker.nextNode();
        node && i < 5000;
        i += 1, node = walker.nextNode()
      ) {
        if (node.nodeType === 1) {
          const by = node as Element;
          for (const name of ['aria-label', 'title', 'alt']) note(attr(by, name), by);
          continue;
        }
        if (!(node as Text).data.trim()) continue;
        // "Your PIN is <b>4821</b>" is one text to a reader of names.
        let by = node.parentElement;
        note((node as Text).data, by || all);
        for (let level = 0; by && by !== all && level < 2; level += 1, by = by.parentElement)
          if (by.childNodes.length > 1 && by.childNodes.length < 12) note(by.textContent || '', by);
      }
    }
    if (held.size === 0) return (text) => text;
    const values = [...held].sort((a, b) => b.length - a.length);
    const isWord = (char: string | undefined) => !!char && /[\p{L}\p{N}]/u.test(char);
    return (given, near = false, at = null) => {
      // How many dots a browser draws says how long the value is.
      let text = given.replace(/[\u2022\u25cf\u2b24\u2219\u25e6\u26ab]{2,}/g, '(hidden)');
      const line = squeeze(text);
      const found = values.filter((value) => line.includes(value));
      if (found.length === 0) return text;
      const close = near || beside.has(line) || (text.length <= 300 && rule.form(text));
      text = line === text ? text : found.some((value) => !text.includes(value)) ? line : text;
      for (const value of found) {
        const telling = value.length >= 6 && /[^\p{L}\s]/u.test(value);
        const inForm = () =>
          !!at &&
          value.length >= 4 &&
          places.some((place) => place.value === value && place.all.contains(at));
        if (!telling && !close && !inForm()) continue;
        let from = 0;
        for (let i = text.indexOf(value); i >= 0; i = text.indexOf(value, from)) {
          const end = i + value.length;
          if (telling || (!isWord(text[i - 1]) && !isWord(text[end]))) {
            text = `${text.slice(0, i)}(hidden)${text.slice(end)}`;
            from = i + '(hidden)'.length;
          } else from = i + 1;
        }
      }
      return text;
    };
  };

  const api: ProtectedFieldWorld = {
    check(target) {
      onChange(observer.takeRecords());
      let el = elementOf(target);
      // A closed shadow root is watched from the first time one of its nodes is asked about.
      const inside = el && el.getRootNode();
      if (inside && inside.nodeType === 11) watch(inside);
      if (!el) return null;
      // Text inside an editable box is judged as the box. A button inside a component is not.
      if (!el.matches(FIELDS)) {
        const button = el.closest('button,a,[role="button"],[role="link"]');
        const holder: Element | null = el.closest(FIELDS);
        if (holder && button && holder.contains(button) && !holder.matches(EDITABLE)) return null;
        el = holder;
      }
      if (!el) return null;
      roots();
      const found = judge(el, newLook());
      if (!found) return null;
      const field = el;
      if (inside && inside.nodeType === 11 && !asked.some((each) => each.deref() === field))
        asked.push(new WeakRef(field));
      return answer(el, found);
    },
    scan() {
      onChange(observer.takeRecords());
      const look = newLook();
      const elements: Element[] = [];
      const fields: ProtectedField[] = [];
      for (const root of roots()) {
        for (const el of root.querySelectorAll(FIELDS)) {
          const found = judge(el, look);
          if (!found) continue;
          elements.push(el);
          fields.push(answer(el, found));
        }
      }
      return { elements, fields };
    },
    mark(target) {
      const el = elementOf(target);
      if (!el) return false;
      markAs(el, 'password');
      const root = el.getRootNode();
      if (root && root.nodeType === 11) watch(root);
      return true;
    },
    remembered() {
      onChange(observer.takeRecords());
      const elements: Element[] = [];
      for (const each of passwords) {
        const el = each.deref();
        if (el) elements.push(el);
      }
      return elements;
    },
    hide(texts, near = []) {
      const hide = hiding();
      return texts.map((text, i) => hide(text, near[i]));
    },
    hider() {
      const hide = hiding();
      return (text, at) => hide(text, false, at);
    },
  };
  store[KEY] = { document, api };
  roots();
  // A shadow root attached to an element already in the page is a change nothing reports. The
  // press that turns its password into text goes through it first.
  for (const type of ['pointerdown', 'keydown', 'focusin', 'click'])
    document.addEventListener(
      type,
      (event) => {
        for (const node of event.composedPath())
          if ((node as Node).nodeType === 11) watch(node as Node);
      },
      { capture: true, passive: true }
    );
  return api;
}

/**
 * Embedded in the page like the two above. Opens the rule in this document and in every frame of
 * the same site, now and as each one loads: the panel can start a script in the main frame only,
 * and a password can be shown inside a frame long before an agent looks. A frame of another site
 * cannot be reached from here; the driver watches those from the moment it is attached.
 */
export function watchProtectedFields(
  open: (view: Window & typeof globalThis) => unknown,
  view: Window & typeof globalThis = globalThis as unknown as Window & typeof globalThis
): boolean {
  const enter = (frame: Element) => {
    try {
      const inner = (frame as HTMLIFrameElement).contentWindow as
        | (Window & typeof globalThis)
        | null;
      if (inner && inner.document) watchProtectedFields(open, inner);
    } catch {
      // Another site's frame.
    }
  };
  open(view);
  for (const frame of view.document.querySelectorAll('iframe,frame')) enter(frame);
  view.document.addEventListener(
    'load',
    (event) => {
      const el = event.target as Element | null;
      if (el && el.nodeType === 1 && /^i?frame$/.test(el.localName)) enter(el);
    },
    true
  );
  return true;
}

/**
 * The isolated world of the agent's driver. The rule keeps what it remembers in it, so every step
 * that asks the rule, the picture guard included, runs there.
 */
export const AGENT_WORLD = 'biorouter-agent';

/** An expression that installs the rule where it runs and answers its `ProtectedFieldWorld`. */
export const PROTECTED_FIELD_WORLD = `(${protectedFieldWorld.toString()})((${protectedWordRule.toString()})(${JSON.stringify(words)}))`;

/** Starts the watch in a new document. The value is true, so nothing of the page is answered. */
export const WATCH_PROTECTED_FIELDS = `(() => { ${PROTECTED_FIELD_WORLD}; return true; })()`;

/** The same for a document and its frames of the same site, from one script in the main frame. */
export const WATCH_PROTECTED_FRAMES = `(() => {
  const rule = (${protectedWordRule.toString()})(${JSON.stringify(words)});
  const world = ${protectedFieldWorld.toString()};
  const watchProtectedFields = ${watchProtectedFields.toString()};
  return watchProtectedFields((view) => world(rule, view));
})()`;

/** `this` is an element; the arguments are none. Answers a `ProtectedField` or null. */
export const CHECK_PROTECTED_FUNCTION = `function () { return ${PROTECTED_FIELD_WORLD}.check(this); }`;

/** `this` is an element that is or was a password input, found where script cannot look. */
export const MARK_PROTECTED_FUNCTION = `function () { return ${PROTECTED_FIELD_WORLD}.mark(this); }`;

/** The arguments are texts of the page and, for each, whether it stands around a field. */
export const HIDE_PROTECTED_FUNCTION = `function (texts, near) { return ${PROTECTED_FIELD_WORLD}.hide(texts, near); }`;
