import words from '../../../../../crates/biorouter-mcp/src/protected_fields/words.json';

/**
 * The half of the field rule (`protectedField.ts`, BB-13) that reads words and knows no page: what
 * a label, a description or a name asks for, and what kind of form a box stands in. The words are
 * data (`crates/biorouter-mcp/src/protected_fields/words.json`), shared with Biorouter Copilot and
 * with the forms Biorouter draws, whose Rust twin is `protected_fields/mod.rs`. `cases.json` beside
 * them is the table both must pass.
 */

export type ProtectedWords = typeof words;

export const PROTECTED_WORDS: ProtectedWords = words;

type Kind = 'password' | 'code' | 'card' | 'key';

/** What the words alone say about one label, name or description. */
export type WordVerdict =
  | { kind: Kind; weight: 'strong' | 'weak' }
  /** "Code" and nothing else: a one time code only when the page says one was sent. */
  | { kind: 'bare-code' }
  /** It names one of these things, but as a topic: "Password policy", "Study card number". */
  | { kind: 'topic' };

/** One box a person types into, by what the page says about it. */
export type FormBox = {
  /** Every name a person reads for it, best first. */
  labels: string[];
  /** A password input, now or earlier. */
  password?: boolean;
  /** The page marks it as part of a card. */
  card?: boolean;
  /** Its type or token says it holds a user name or an email address. */
  who?: boolean;
  /** Its type or token says it holds something else: a date, a city, a search. */
  other?: boolean;
};

export type FormFacts = {
  boxes: FormBox[];
  buttons: string[];
  /** Headings and legends, in the form and over it, and the name of its dialog. */
  headings: string[];
  /** The lines right above the form. */
  above: string;
  /** The sentences of the form, without the labels of its boxes. */
  text: string;
  /**
   * It is a whole page or window, where nothing says which boxes belong together: many boxes, or a
   * **Save**, do not make a sign-in form of a password box and the user name box beside it.
   * Rust goes one step further in the window of an app, where **Save** keeps a document: there a
   * password box alone over it protects only itself. In a page it protects the boxes beside it.
   */
  window?: boolean;
};

export type FormVerdict = {
  /**
   * The three forms where every box is protected unless it is plainly something else: one that
   * signs a person in, one that checks a code, one that takes a payment. Null for a data form.
   */
  kind: 'account' | 'verify' | 'payment' | null;
  /** It has something of an account, so "PW" and "MFA" are not measurements. */
  signs: boolean;
  /** It says a code was sent, or its button checks one: "Code" is that code. */
  sent: boolean;
  /** It takes a payment, however many other questions it has. */
  pays: boolean;
  /** It has a box for the number or the code of a card. */
  card: boolean;
  /** It holds a password box, or a box for a card number, however many other questions it has. */
  holds: Kind | null;
};

/** A box, with everything else the page says about it. */
export type AskedBox = FormBox & {
  description?: string;
  /** What a program calls it: `name`, `id`. */
  names?: string[];
  /** A postal code, which is a "PIN code" in some countries. */
  postal?: boolean;
  /** The page asks the browser for a new password in it, as REDCap does on every box. */
  fresh?: boolean;
  /** It takes several lines: never a password, a code or a card number without a label. */
  lines?: boolean;
  /** It is chosen from a list: only the expiry of a card. */
  picked?: boolean;
  /** For a box that says nothing of its own: the names of the group it stands in. */
  group?: () => string[];
};

export type Asked = {
  kind: Kind;
  /** Its words, a card number beside it, or the kind of form it stands in. */
  by: 'says' | 'beside-card' | 'account' | 'verify' | 'payment';
};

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
  /** What kind of form it is, by its boxes, its buttons and the words around them. */
  formOf(facts: FormFacts): FormVerdict;
  /** What a box asks for, or null: by its own words, then by the kind of form it stands in. */
  asks(box: AskedBox, form: () => FormVerdict): Asked | null;
  /** The words of a show or hide control, and whether they name the password. */
  reveal(text: string): 'password' | 'any' | null;
  /** It says nothing of its own: "", "Enter the code", "123456", "Digits group 1 of 4". */
  quiet(text: string): boolean;
  /**
   * It stands beside a box and is no name of it: "*", "(required)", "At least 8 characters", "Find
   * it under Settings."
   */
  nameless(text: string): boolean;
  /**
   * For a line with nothing around it to go by: any mention of one of these things counts, unless it
   * plainly asks about something else, as "How often do you change your password?" does.
   */
  form(text: string): boolean;
  /** The same for a question Biorouter draws, where one about habits counts too. */
  drawn(text: string): boolean;
  /**
   * It is the plain name of a thing, "Password policy": at most eight words, no question, with its
   * mark or without it, and no word that speaks to the person or tells them to do something.
   */
  isPlainName(text: string): boolean;
  /**
   * Each of `things` the name holds is something else by the words right beside it: "Password
   * policy", "Study card number". A word further off does not make it so. The longest come first.
   */
  isAnotherThing(text: string, things: string[]): boolean;
  /** All the words of a name a program gives: `pinSite2` is "pin site 2". None of a very long one. */
  nameWords(text: string): string;
};

/** Self-contained: embedded in the page with `toString()`. */
export function protectedWordRule(words: ProtectedWords): WordRule {
  type Table = Partial<Record<Kind, string[]>>;
  const KINDS: Kind[] = ['password', 'code', 'card', 'key'];
  const [passwordKind] = KINDS;
  const LONGEST = 1200;
  const written = (text: string) =>
    String(text || '')
      .slice(0, LONGEST)
      .replace(/#/g, ' number ')
      .normalize('NFKD')
      .replace(/\p{M}+/gu, '');
  const lower = (text: string) => text.toLowerCase().replace(/\u03c2/g, '\u03c3');
  const split = (text: string): string[] => text.match(/[\p{L}\p{N}]+/gu) || [];
  const isNumber = (word: string) => /^\p{N}+$/u.test(word);
  /** The words as they stand: of a list, and of a name a program gives. */
  const asWritten = (text: string) => split(lower(written(text)));
  const phrases = (list: string[]) => list.map(asWritten).filter((phrase) => phrase.length > 0);
  const set = (list: string[]) => new Set(list.map((word) => asWritten(word).join(' ')));
  const filler = set(words.filler);
  const tellsNote = set(words.tellsNote);
  const typeAfter = set(words.typeAfter);
  /** "You", "please", "here": words that speak to the person. */
  const person = set(words.form.person);
  const empty = (word: string) => filler.has(word) || isNumber(word);
  /** The parts of a text, with what is between them: a bracket, a comma, a dash beside a space. */
  const parts = (text: string) => text.split(/([^\p{L}\p{N}\s'’_-]|\n|\s-+|-+\s)/u);
  /**
   * The word at `i` ends a name: only a number or a unit comes after it, or "required", and it is
   * not said to the person, as in "PIN please type".
   */
  const endsName = (all: string[], i: number) => {
    const last = all[i - 1] || '';
    return (
      all.slice(0, i).some((word) => !empty(word)) &&
      !person.has(last) &&
      last !== 'to' &&
      all
        .slice(i + 1)
        .every(
          (word, at, after) =>
            isNumber(word) ||
            typeAfter.has(word) ||
            (tellsNote.has(word) && !person.has(word)) ||
            (word === 'number' && isNumber(after[at + 1] || ''))
        )
    );
  };
  /**
   * "Type" is a kind of thing at the end of a name ("PIN type", "Token type 2") and before "of".
   * Anywhere else, and in brackets after a name, it tells a person what to do: "Password (type
   * here)", "API key - type it here", "PIN (please type)". There it is read as "enter".
   */
  const folded = (given: string) => {
    const text = written(given);
    if (!/type/i.test(text)) return text;
    let named = false;
    let aside = false;
    return parts(text)
      .map((part, i) => {
        if (i % 2 > 0) {
          if (/[([{]/.test(part)) aside = named;
          if (/[)\]}]/.test(part)) aside = false;
          return part;
        }
        const all = split(part).map(lower);
        const isThing = (at: number) => all[at + 1] === 'of' || (!aside && endsName(all, at));
        named = named || all.some((word) => !empty(word));
        let at = -1;
        return part.replace(/[\p{L}\p{N}]+/gu, (word) => {
          at += 1;
          return all[at] === 'type' && !isThing(at) ? 'enter' : word;
        });
      })
      .join('');
  };
  const plain = (text: string) => lower(folded(text));
  const tokens = (text: string) => split(plain(text));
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
  const cardBox = phrases(words.cardBox);
  const cardWard = set(words.cardWard);
  const expiryList = phrases(words.expiry);
  const provesList = phrases(words.proves);
  const needsSignList = byKind(words.needsSign).flatMap(({ list }) => list);
  const topicBefore = phrases(words.topicBefore);
  const topicSaid = phrases(words.topicSaid);
  const recordBefore = phrases(words.recordBefore);
  const recordAnswer = phrases(words.recordAnswer);
  const recordSure = set(words.recordSure);
  const recordWords = set([...words.recordSure, ...words.recordAfter]);
  const noteList = phrases(words.note);
  const noteRest = set(words.noteRest);
  const question = phrases(words.question);
  const asksWhat = phrases(words.asksWhat);
  const handAsk = phrases(words.handAsk);
  const handVerb = set(words.handVerb);
  const handTo = set(words.handTo);
  const handHave = phrases(words.handHave);
  const handWith = phrases(words.handWith);
  const handWhat = phrases(words.handWhat);
  const handNot = set(words.handNot);
  const handOf = set(words.handOf);
  const handPart = set(words.handPart);
  const handAbout = set(words.handAbout);
  const handOther = set(words.handOther);
  const handBy = set(words.handBy);
  const pinOther = set(words.pinOther);
  const secretOther = set(words.secretOther);
  const [credential, credentialDegree, credentialLogin] = [
    words.form.credential,
    words.form.credentialDegree,
    words.form.credentialLogin,
  ].map(set);
  const identityList = phrases(words.identity);
  const signIn = phrases(words.signIn);
  const signInId = phrases(words.signInId);
  const signUp = phrases(words.signUp);
  const setPassword = phrases(words.setPassword);
  const setsPin = set(words.setsPin);
  const verifying = phrases(words.verifying);
  const verifyWhole = phrases(words.verifyWhole);
  const checkYours = phrases(words.checkYours);
  const payNow = phrases(words.payNow);
  const payAmount = phrases(words.payAmount);
  const orderList = phrases(words.order);
  const amountList = phrases(words.amount);
  const owed = phrases(words.owed);
  const cardSaid = phrases(words.cardSaid);
  const payTitle = phrases(words.payTitle);
  const cardExpiry = phrases(words.cardExpiry);
  const cardHolder = phrases(words.cardHolder);
  const cardCodeList = phrases(words.cardCode);
  const revealList = phrases(words.reveal);
  const sentList = phrases(words.sent);
  const proof = phrases(words.proof);
  const delivered = phrases(words.delivered);
  const deliveredApart = phrases(words.deliveredApart);
  const contact = phrases(words.contact);
  const askBelow = phrases(words.askBelow);
  const askBelowWhat = phrases(words.askBelowWhat);
  const asked = set(words.asked);
  const askedOther = phrases(words.askedOther);
  const askedAfter = set(words.askedAfter);
  const services = phrases(words.services);
  const tokenOther = set([...words.tokenOther, ...words.codeOther, ...words.cardStudy]);
  const purpose = set(words.purpose);
  const nameLinks = set(words.nameLinks);
  const cardPay = set(words.cardPay);
  const topicAfter = set(words.topicAfter);
  const ask = set(words.ask);
  const not = set(words.not);
  const hint = set(words.hint);
  const neutralWords = set(words.neutral);
  const repeatsList = phrases(words.repeats);
  const nameNumbered = set(words.nameNumbered);
  const namelessList = phrases(words.nameless);
  const bareCode = set(words.bareCode);
  const codeOther = set(words.codeOther);
  const placeWords = set([...words.place, ...words.neutral]);
  const nameOther = set(words.nameOther);
  const signInAfter = set(words.signInAfter);
  const sentTo = set(words.sentTo);
  const proofOf = set(words.proofOf);
  const verifyTail = set(words.verifyTail);
  const codeAsk = set(words.codeAsk);
  const codeFrom = set(words.codeFrom);
  const codeFromWith = set(words.codeFromWith);
  const registration = set(words.registration);
  const articles = set(words.articles);
  const accountThing = set(words.accountThing);
  const saves = set(words.saves);
  const signature = set(words.signature);
  const signsOn = set(words.signsOn);
  const tellsTo = set(words.tellsTo);
  const tellsRest = set(words.tellsRest);
  const rulesTo = set(words.rulesTo);
  const rulesRest = set(words.rulesRest);
  const namePass = set(words.namePass);
  const nameTail = set(words.nameTail);
  const nameFiller = set(words.nameFiller);
  const nameChannel = set(words.nameChannel);
  const elsewhereWords = set([...words.elsewhere, ...words.codeOther, ...words.boxOther]);
  const elsewhereSure = set([...words.codeOther, ...words.boxOther]);
  const elsewhereWith = set(words.elsewhereWith);
  const elsewhereNot = set([...words.elsewhereNot, ...words.asked]);
  const cardStudy = set(words.cardStudy);
  const headed = KINDS.map((kind) => {
    const { heads, after } = (words.headed as Record<string, { heads: string[]; after: string[] }>)[
      kind
    ] || { heads: [], after: [] };
    return { kind, heads: set(heads), after: set(after) };
  });
  /** "apikey", "passphrase": a phrase of several words written as one. */
  const joined = new Map(
    strong.flatMap(({ kind, list }) =>
      list.filter((phrase) => phrase.length > 1).map((phrase) => [phrase.join(''), kind] as const)
    )
  );

  const at = (all: string[], phrase: string[], start: number) =>
    phrase.every((word, i) => all[start + i] === word);
  const find = (all: string[], phrase: string[], from = 0) => {
    for (let i = from; i + phrase.length <= all.length; i += 1) if (at(all, phrase, i)) return i;
    return -1;
  };
  const has = (all: string[], list: string[][]) => list.some((phrase) => find(all, phrase) >= 0);
  const same = (a: string[], b: string[]) => a.length === b.length && at(a, b, 0);
  /** Not "Enter your", not a number. A "type" that is left is a kind of thing (`folded`). */
  const meaning = (all: string[]) => all.filter((word) => !empty(word) || word === 'type');
  const apart = (text: string) =>
    String(text || '')
      .slice(0, LONGEST)
      .split(/[.!?;:\n。！？；：]+/u);
  const sentences = (text: string) =>
    apart(text)
      .map(tokens)
      .filter((all) => all.length > 0);
  /** "Do you share your password with anyone?", "Passwords: how many?": about it, not for it. */
  const asksAbout = (text: string) => {
    const said = /^\s*¿?([^.!?;:\n。！？；：]+:)?([^.!?;:\n。！？；：]+)[?？]\s*$/u.exec(text);
    const all = said ? tokens(said[2]) : [];
    return all.length > (said?.[1] ? 3 : 4) && !asksWhat.some((phrase) => at(all, phrase, 0));
  };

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
  /**
   * What is written down is when, how often or whether: "Date password was last changed", "Time to
   * enter passcode", "Verification code received (Y/N)", "API key rotation date". Any other word
   * after the phrase, a number among them, and it is a request with a note: "sent to your phone".
   * So is "Enter your password, date" and "Date and password".
   */
  const isRecorded = (all: string[], start: number, end: number) => {
    const first = all.findIndex((word) => !filler.has(word));
    const before = all.slice(0, start);
    const heads = recordBefore.some((phrase) => first < start && at(before, phrase, first));
    const joins = (word: string, i: number) =>
      (word === 'and' || word === 'or') && !recordSure.has(before[i + 1] || '');
    if (heads && !before.some(joins)) return true;
    if (askedFor(all, start)) return false;
    const after = all.slice(end).filter((word) => word !== 's');
    return (
      recordAnswer.some(
        (it) => after.length >= it.length && at(after, it, after.length - it.length)
      ) ||
      (after[0] !== 'and' &&
        after.some((word) => recordSure.has(word)) &&
        after.every((word) => word === 'and' || recordWords.has(word)))
    );
  };
  /** "Type of password", "types of access token": which kind, unless the thing is asked for too. */
  const isKindOf = (all: string[], start: number) =>
    all[start - 1] === 'of' &&
    /^types?$/.test(all[start - 2] || '') &&
    !all.slice(start).some((word) => word === 'and' || word === 'or');
  /** "Password policy", and "Kit code sent to the site", which has a code of its own. */
  const isOther = (all: string[], start: number, end: number) =>
    topicAfter.has(all[end] || '') ||
    askedOther.some((phrase) => at(all, phrase, start)) ||
    (bareCode.has(all[start]) && codeOther.has(all[start - 1] || ''));
  /**
   * "The secret to a long life", "the best kept secret". "The secret to continue" and "the secret for
   * the webhook" are a key.
   */
  const isSecretOf = (all: string[], start: number, end: number) =>
    end - start === 1 &&
    all[start] === 'secret' &&
    (secretOther.has(all[start - 1] || '') ||
      (all[end] === 'to' &&
        !/^(?:continue|proceed|unlock|sign|log|connect)$/.test(all[end + 1] || '')) ||
      (all[end] === 'for' && !/^(?:the|this|your|our|my)$/.test(all[end + 1] || '')));
  /** "The last digits of your", "a photo of the": what follows is given with it. */
  const partOf = (said: string[]) =>
    said.reduce(
      (from, word, i) =>
        handPart.has(word) && said[i + 1] === 'of' && articles.has(said[i + 2] || '')
          ? i + 2
          : from,
      0
    );
  /** Another thing is spoken of before the phrase: "your thoughts on", "the color of the". */
  const breaksOff = (said: string[]) =>
    said.slice(partOf(said)).some((word, i) => i > 0 && handOf.has(word));
  /**
   * The phrase after these words is what is given: "me your", "us with the new server". In "your
   * thoughts on", "the last time you lost your" and "a story about your" it is something else, and
   * so it is after more words than `most`.
   */
  const isObject = (given: string[], most: number) => {
    // "Your user name and your password": each of them is asked for.
    const and = given.reduce(
      (from, word, i) =>
        /^(?:and|or)$/.test(word) && articles.has(given[i + 1] || '') ? i + 1 : from,
      0
    );
    const said = given
      .slice(Math.max(and, partOf(given)))
      .filter(
        (word, i, its) =>
          !handTo.has(word) &&
          !(handBy.has(word) && [its[i - 1], its[i + 1]].some((next) => handTo.has(next || '')))
      );
    const first = said.findIndex((word) => !empty(word));
    const names = first < 0 ? [] : said.slice(first);
    return (
      !breaksOff(said) &&
      // "A story about your", "ways you remember".
      !names.some(
        (word) => (articles.has(word) && word !== 'new') || /^(?:you|they)$/.test(word)
      ) &&
      !names.some((word) => handAbout.has(word)) &&
      names.filter((word) => !empty(word)).length < most
    );
  };
  /**
   * The words ask the person to hand it over: "Can you share your password with me?", "Can I have
   * the password so I can sign in?", "If yes, what is the password?". "Could you tell us how often
   * you change your password?" and "Would you share your password with a friend?" do not. Neither do
   * "Can you share your thoughts on passwords?" and "What is the secret to a long life?", which ask
   * for something else.
   */
  const isHandedOver = (all: string[], start: number, end: number) => {
    const before = all.slice(0, start).filter((word) => word !== 'please');
    const after = all.slice(end);
    /** Where the last of these phrases before it ends, or 0. */
    const past = (list: string[][]) =>
      Math.max(
        0,
        ...list.flatMap((phrase) =>
          before.map((_, i) => (at(before, phrase, i) ? i + phrase.length : 0))
        )
      );
    const plainly = (from: number) => !before.slice(from).some((word) => handNot.has(word));
    const [what, have, asks] = [handWhat, handHave, handAsk].map(past);
    const verbs = before.flatMap((word, i) => (handVerb.has(word) ? i + 1 : []));
    // "Would you mind sharing it?", but not "Can you describe your experience sharing it?".
    const asking = verbs.filter(
      (i) =>
        !/ing$/.test(before[i - 1]) ||
        before.slice(asks, i - 1).every((word) => word === 'mind' || empty(word))
    );
    const [verb = 0, last = 0] = [asking.pop(), verbs.pop()];
    if (handAbout.has(after[0] || '') || isSecretOf(all, start, end)) return false;
    if (what > 0 && plainly(what) && isObject(before.slice(what), 4)) return true;
    if (have > 0 && plainly(have) && isObject(before.slice(have), 6)) return true;
    const toMe = handTo.has(before[verb] || '');
    // "with your partner", "tell a stranger".
    const other = after.findIndex((word) => handOther.has(word));
    if (after.slice(Math.max(0, other - 3), Math.max(0, other)).some((word) => handBy.has(word)))
      return false;
    if (verb > 0 && !toMe && before.slice(verb).some((word) => handOther.has(word))) return false;
    if (!plainly(asks > 0 && asks < verb ? asks : verb)) return false;
    // "Können Sie mir Ihr Passwort nennen?"
    const late = asks > 0 && handVerb.has(after[after.length - 1] || '');
    if (late || (verb > 0 && (asks > 0 ? verb > asks : toMe && !isQuestion(all))))
      return isObject(before.slice(verb || asks), 6);
    if (!has(all, handWith) && after[0] !== 'please') return false;
    return last > 0 ? isObject(before.slice(last), 6) : !breaksOff(before.slice(asks));
  };
  /**
   * A phrase that is talked about rather than asked for: `about` a thing of its own ("Password
   * policy"), or only `said`, in a question, as forgotten or with a "not", which a request beside
   * it undoes.
   */
  const talkOf = (all: string[], start: number, end: number): 'about' | 'said' | null => {
    if (isOther(all, start, end) || isKindOf(all, start)) return 'about';
    const before = all.slice(0, start);
    if (before.some((word) => not.has(word)) || isRecorded(all, start, end)) return 'said';
    if (askedFor(all, start) || isHandedOver(all, start, end)) return null;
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
  type Strong = { hit: Kind | null; handed: boolean; about: boolean; said: Kind | null };
  /** Strong words of one sentence. `onlyAsked` keeps only what the sentence asks for. */
  const strongIn = (all: string[], onlyAsked: boolean): Strong => {
    const out: Strong = { hit: null, handed: false, about: false, said: null };
    const wants = (kind: Kind, start: number, end: number) => {
      const talk = talkOf(all, start, end);
      if (talk === 'about') out.about = true;
      else if (talk) out.said = out.said || kind;
      else if (!onlyAsked || askedFor(all, start) || meaning(all.slice(0, start)).length === 0) {
        out.hit = kind;
        out.handed = isHandedOver(all, start, end);
      }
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
      const pays =
        rest.length === 0 || rest.some((word) => cardPay.has(word)) || isHandedOver(all, i, end);
      if (!pays || rest.some((word) => cardStudy.has(word))) out.about = true;
      else if (wants('card', i, end)) return out;
    }
    all.forEach((word, i) => {
      const next = all[i + 1];
      const kind = joined.get(word);
      if (kind && !out.hit) wants(kind, i, i + 1);
      // "Employee PIN", "Slack token", "DB pass": the word before says whose or what for.
      const before = all[i - 1] === 's' ? all[i - 2] : all[i - 1];
      const ends =
        next === undefined || askedAfter.has(next) || empty(next) || /^(?:for|on)$/.test(next);
      for (const { kind, heads, after } of headed)
        if (!out.hit && ends && heads.has(word) && after.has(before || '')) wants(kind, i, i + 1);
      // "OpenAI key", "Hugging Face token": a key alone can be the key of a map.
      const service = services.some((it) => i >= it.length && at(all, it, i - it.length));
      if (!out.hit && ends && service && /^(?:key|token|secret)$/.test(word))
        wants('key', i, i + 1);
    });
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
    all.findIndex(
      (word, i) =>
        bareCode.has(word) &&
        !codeOther.has(all[i - 1] || '') &&
        // "Code of conduct".
        !askedOther.some((phrase) => at(all, phrase, i))
    );
  /** The sentence is about a code that reached the person: "the code we emailed you". */
  const arrives = (all: string[]) =>
    has(all, delivered) ||
    (has(all, sentList) && all.some((word) => sentTo.has(word))) ||
    (has(all, proof) && all.some((word) => proofOf.has(word)));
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

  /**
   * "Zulip token": whose token it is and nothing more, whatever the service. A study has tokens of
   * its own, "Reward token" and "Participant token".
   */
  const isServiceToken = (text: string) => {
    const all = tokens(text).filter((word) => !hint.has(word) && !tellsNote.has(word));
    const start = all.findIndex((word) => !filler.has(word));
    const said = all.slice(Math.max(0, start));
    const whose = said.slice(0, -1);
    return (
      said[said.length - 1] === 'token' &&
      whose.length > 0 &&
      whose.length < 5 &&
      !isQuestion(said) &&
      !whose.some((word) => empty(word) || tokenOther.has(word))
    );
  };

  /**
   * "Password (min. 8 characters)" is "Password": what to choose is no topic of its own. And
   * "Password / date" asks for two things, as "Password and date" does.
   */
  const withoutRules = (text: string) =>
    String(text || '')
      .replace(/\s*[,/&+]\s*(?=(?:date|time)(?![\p{L}\p{N}]))/giu, ' and ')
      .replace(/[([（]([^()[\]（）]*)[)\]）]/g, (all, inside: string) =>
        rulesOnly(inside) ? ' ' : all
      );
  /**
   * "Password (change it after login)", "PIN sent to your phone" and "To continue, enter your PIN"
   * say the name and then something to the person, as "PIN - at least 4 digits" does. A note never
   * makes the name another thing. It is one only when all of it is: "PIN sent (Y/N)" and "Password
   * expires on" are records. Before "enter" the end of it is enough: "Time to sign in: enter".
   *
   * Only a name that asks for nothing as a whole is read again without its note: in "Enter the code
   * we sent to your phone" the note is what says which code.
   */
  const withoutNote = (text: string) => {
    if (/[?？]/.test(text)) return text;
    const all = tokens(text);
    const starts = (i: number) => noteList.some((phrase) => at(all, phrase, i));
    const rest = (word: string) => noteRest.has(word) || isNumber(word);
    const asked = all.findIndex((word, i) => i > 0 && ask.has(word));
    const told = all.some((_, i) => i < asked && starts(i) && all.slice(i, asked).every(rest));
    const start = told ? asked : 0;
    const first = all.findIndex((word, i) => i >= start && !filler.has(word));
    const end = all.findIndex((_, i) => {
      const tail = all.slice(i);
      return i > first && ((starts(i) && tail.every(rest)) || rulesOnly(tail.join(' ')));
    });
    if (first < 0 || (start === 0 && end < 0)) return text;
    // As it is written: "iPad PIN" of "iPad PIN sent to your phone".
    const name = split(folded(text))
      .slice(start, end < 0 ? all.length : end)
      .join(' ');
    // "TFA (%)" stays a measure.
    return text.includes('%') ? `${name} %` : name;
  };

  /**
   * The last word of a name is the thing it asks for: "Caregiver PIN", "REDCap credentials", "TOTP
   * secret". So is a "PIN for the tablet". A PIN is written in capitals, a pin in a bone is not,
   * and a study has PINs of its own: "Participant PIN", "PIN for the site".
   */
  const namedLast = (text: string): Kind | null => {
    for (const said of apart(text)) {
      const [written, all] = [split(folded(said)), tokens(said)];
      let end = all.length;
      const note = (word: string) =>
        tellsNote.has(word) ||
        hint.has(word) ||
        isNumber(word) ||
        /^(?:digits?|number|code|again|here|below)$/.test(word);
      while (end > 0 && note(all[end - 1])) end -= 1;
      const last = end - 1;
      const whose = all[last - 1] === 's' ? all[last - 2] : all[last - 1];
      const asks = (i: number) => talkOf(all, i, i + 1) === null;
      const isPin = (i: number) => written[i] === 'PIN' && asks(i);
      const to = all.findIndex(
        (word, i) => word === 'for' && articles.has(all[i + 1] || '') && i + 2 < end && isPin(i - 1)
      );
      if (to > 0 && !pinOther.has(all[last])) return 'code';
      if (!whose || empty(whose)) continue;
      if (isPin(last) && !pinOther.has(whose)) return 'code';
      if (all[last] === 'secret' && !secretOther.has(whose) && asks(last)) return 'key';
      if (all[last] === 'credentials' && isLogin(all) && asks(last)) return passwordKind;
    }
    return null;
  };

  const label = (given: string): WordVerdict | null => {
    const text = withoutRules(given);
    const found = labelOf(text);
    const bare = withoutNote(text);
    if ((found && 'weight' in found) || bare === text) return found;
    const named = labelOf(bare);
    return named && 'weight' in named ? named : found;
  };
  /** "Could you share your PIN with me?": a word that counts alone counts where it is asked for. */
  const handedWeak = (all: string[]): Kind | null => {
    for (const { kind, list } of weak)
      for (const phrase of list) {
        const [i, end] = [find(all, phrase), find(all, phrase) + phrase.length];
        const next = all[end];
        const ends = !next || askedAfter.has(next) || /^(?:for|on|so|with|please|if)$/.test(next);
        if (i < 1 || !ends || !isHandedOver(all, i, end)) continue;
        const whose = all[i - 1];
        if (!/^(?:an?|any|no|of)$/.test(whose) && !tokenOther.has(whose) && !talkOf(all, i, end))
          return kind;
      }
    return null;
  };
  const labelOf = (text: string): WordVerdict | null => {
    const foreign = unspacedVerdict(text);
    if (foreign) return foreign;
    let about = false;
    let said: Kind | null = null;
    const all = sentences(text);
    const aside = asksAbout(text);
    for (const sentence of all) {
      const found = strongIn(sentence, false);
      if (found.hit && aside && !found.handed) return { kind: 'topic' };
      if (found.hit) return { kind: found.hit, weight: 'strong' };
      about = about || found.about;
      said = said || found.said;
    }
    if (all.some(labelArrives)) return { kind: 'code', weight: 'strong' };
    if (said && asksBelow(text)) return { kind: said, weight: 'strong' };
    if (about || said) return { kind: 'topic' };
    const asks = all.map(handedWeak).find(Boolean) || namedLast(text);
    if (asks) return { kind: asks, weight: 'weak' };
    const rest = meaning(tokens(text));
    for (const { kind, list } of weak) {
      // "Enter your clave de acceso": its own "de" is a word without meaning too.
      if (whole(text, list) || (rest.length > 0 && list.some((it) => same(rest, meaning(it)))))
        return { kind, weight: 'weak' };
    }
    if (isServiceToken(text)) return { kind: 'key', weight: 'weak' };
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

  /** "Nurse credentials" and "Credentials (MD, RN)" are degrees, "Nurse portal credentials" no. */
  const isLogin = (all: string[]) =>
    all.some((word) => credentialLogin.has(word)) ||
    !all.some((word) => credentialDegree.has(word));

  const LONGEST_NAME = 200;
  const camelWords = (text: string) =>
    asWritten(
      String(text || '')
        .slice(0, LONGEST_NAME)
        .replace(/([\p{Ll}\p{N}])(\p{Lu})/gu, '$1 $2')
        .replace(/(\p{Lu}+)(\p{Lu}\p{Ll})/gu, '$1 $2')
    );
  const nameTokens = (text: string) =>
    camelWords(text)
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

  /** `db_pass`, `smtpPwd`, `psw`: a password where the page asks for a new one and says no more. */
  const isPassName = (text: string) => {
    const all = nameTokens(text);
    while (all.length > 1 && nameTail.has(all[all.length - 1])) all.pop();
    const last = all[all.length - 1] || '';
    return (
      namePass.has(last) ||
      /(?:pwd|psw|pword|pswd)$|(?:db|user|my|smtp|admin|root|new|mail)pass$/.test(last)
    );
  };

  /** The sentence is this request and nothing more: "Verify your email address to continue". */
  const requests = (all: string[], list: string[][]) => {
    const start = all.findIndex((word) => !tellsNote.has(word));
    return list.some(
      (phrase) =>
        at(all, phrase, start) &&
        all.slice(start + phrase.length).every((word) => verifyTail.has(word) || empty(word))
    );
  };
  /**
   * The sentence asks for a code and nothing more ("Enter the 6-digit code to continue", "Use a
   * backup code"), or for the one a person reads on something of theirs ("Enter the code shown on
   * your phone"). "Enter the code of the ward" and "Enter the code shown on the kit" are neither.
   */
  const requestsCode = (all: string[]): 'alone' | 'read' | null => {
    const start = all.findIndex((word) => !tellsNote.has(word));
    if (!codeAsk.has(all[start] || '')) return null;
    let i = start + 1;
    while (i < all.length && (empty(all[i]) || (all[i] === 'one' && all[i + 1] === 'of'))) i += 1;
    const names = weak.flatMap(({ kind, list }) => (kind === 'code' ? list : []));
    const long = Math.max(0, ...names.filter((it) => at(all, it, i)).map((it) => it.length));
    // "Enter the codes" is about a codebook.
    if (!long && (!bareCode.has(all[i] || '') || all[i] === 'codes')) return null;
    const rest = all.slice(i + (long || 1));
    const ends = (tail: string[]) => tail.every((word) => verifyTail.has(word) || empty(word));
    const from = rest.findIndex((word) => codeFrom.has(word));
    if (from > 0 && rest.slice(0, from).every((word) => codeFromWith.has(word) || empty(word)))
      if (ends(rest.slice(from + 1).filter((word) => !codeFrom.has(word)))) return 'read';
    // "Use the code", "Enter a code" and "Enter the 3-digit code" are said of any code.
    const said = all.slice(start + 1, i);
    const any =
      (all[start] === 'use' && long < 2) ||
      (!long && said.some((word) => word === 'a' || word === 'an' || /^[0-3]$/.test(word)));
    return !any && ends(rest) ? 'alone' : null;
  };
  const codeWasSent = (text: string) => {
    const all = sentences(text);
    // "Enter the 6 digits we sent" has no word for code.
    const code = (sentence?: string[]) =>
      !!sentence && (codeAt(sentence) >= 0 || sentence.some((word) => /^digits?$/.test(word)));
    return all.some((sentence, i) => {
      const beside = () => code(all[i - 1]) || code(all[i + 1]);
      return (
        strongIn(sentence, false).hit === 'code' ||
        requestsCode(sentence) === 'read' ||
        (codeAt(sentence) >= 0 && (arrives(sentence) || has(sentence, checkYours))) ||
        (code(sentence) && has(sentence, delivered)) ||
        // "Check your phone is charged" is no message, "Check your phone" beside a code is one.
        ((has(sentence, deliveredApart) || requests(sentence, checkYours)) && beside())
      );
    });
  };
  /** The text asks a person to show who they are, or for a code. */
  const verifies = (text: string) =>
    codeWasSent(text) ||
    sentences(text).some((all) => {
      if (requestsCode(all) || requests(all, verifyWhole)) return true;
      return verifying.some((phrase) => {
        const i = find(all, phrase);
        // "Do you use an authenticator app?", "No two-factor authentication is needed."
        return i === 0 || (i > 0 && !isQuestion(all) && !all.slice(0, i).some((it) => not.has(it)));
      });
    });

  const form = (given: string, drawn = false): boolean => {
    const text = withoutRules(given);
    const bare = withoutNote(text);
    return formOfLabel(text, drawn) || (bare !== text && formOfLabel(bare, drawn));
  };
  /** `drawn`: a question Biorouter draws, where one about habits is refused like any other. */
  const formOfLabel = (text: string, drawn: boolean): boolean => {
    const verdict = label(text);
    if (verdict && 'weight' in verdict) return true;
    const { form: strict } = words;
    const holds = [
      ...byKind(words.strong, words.labelOnly, strict.holds).flatMap(({ list }) => list),
      ...cardNumber,
      ...(drawn ? phrases(strict.holdsDrawn) : []),
    ];
    const [allow, habit, abroad, receive, account] = [
      [...strict.allow, ...words.askedOther],
      [...(drawn ? [] : strict.question), ...strict.counted],
      drawn ? [] : strict.questionAbroad,
      strict.receive,
      strict.account,
    ].map(phrases);
    const [other, bank, measured, measures, pinClinic, tokenAfter] = [
      strict.accountOther,
      strict.accountBank,
      strict.measured,
      strict.measures,
      strict.pinClinic,
      strict.tokenAfter,
    ].map(set);
    const any = (all: string[], list: Set<string>) => all.some((word) => list.has(word));
    if (whole(text, phrases([...strict.whole.password, ...strict.whole.card]))) return true;
    // "TFA (%)" is a trans fatty acid.
    if (!text.includes('%') && whole(text, phrases(strict.whole.code))) return true;
    const every = tokens(text);
    // "Type of credentials", "Credentials type".
    const isKind = every.some(
      (word, i) => word === 'type' && (every[i + 1] === 'of' || credential.has(every[i - 1] || ''))
    );
    if (any(every, credential) && isLogin(every) && !isKind) return true;
    if (has(every, account) && (any(every, bank) || !any(every, other))) return true;
    const below = asksBelow(text);
    const opens = (list: string[][]) => (all: string[]) =>
      list.some((phrase) => at(all, phrase, 0));
    const habitAbroad = asksAbout(text) && sentences(text).some(opens(abroad));
    return sentences(text).some((all) => {
      // "How often do you ...", "Do you use ...". Any other question asks for the thing.
      const habitual = !below && (habitAbroad || opens(habit)(all));
      return holds.some((phrase) => {
        for (let i = find(all, phrase); i >= 0; i = find(all, phrase, i + 1)) {
          const before = all.slice(0, i);
          const about =
            (habitual && !isHandedOver(all, i, i + phrase.length)) ||
            isOther(all, i, i + phrase.length) ||
            isKindOf(all, i) ||
            (!below && isRecorded(all, i, i + phrase.length)) ||
            // "PWd (mm)", "PW thickness".
            (measured.has(phrase.join(' ')) && any(all, measures)) ||
            (cardNumber.includes(phrase) && any(all, cardStudy)) ||
            // "Pin site" is a place on a bone.
            (phrase[0] === 'pin' && pinClinic.has(all[i + 1])) ||
            // "Token test", "Token given at visit end"; "Token for the bot" asks for one.
            (phrase[0] === 'token' && i + 1 < all.length && !tokenAfter.has(all[i + 1])) ||
            // "Reward token".
            (phrase[0] === 'token' && tokenOther.has(all[i - 1] || '')) ||
            before.some((word) => not.has(word)) ||
            has(before, receive) ||
            allow.some((ok) => find(all, ok) >= 0);
          if (!about) return true;
        }
        return false;
      });
    });
  };

  /** What tells the person to do something. */
  const act = set([
    ...words.form.act,
    ...words.ask,
    ...words.askBelow,
    ...words.tellsTo,
    ...words.codeAsk,
    ...words.handVerb,
    ...words.saves,
  ]);
  const asksWithout = set(words.form.asks);
  const questions = phrases(words.form.questionAbroad);
  const isPlainName = (given: string) => {
    const text = written(given);
    const all = split(lower(text));
    // Past what is read, there may be anything.
    if (String(given || '').length > LONGEST || /[?¿؟‽⸮]/u.test(text)) return false;
    if (all.length === 0 || all.length > 8) return false;
    // "What is the password policy", "When password was reset": a question without its mark.
    if (all.some((word) => asksWithout.has(word))) return false;
    if (sentences(text).some((said) => questions.some((phrase) => at(said, phrase, 0))))
      return false;
    // The name itself ends where a note in brackets or after a dash begins.
    const name: string[][] = [];
    for (const [i, part] of parts(text).entries()) {
      const its = i % 2 > 0 ? [] : split(lower(part));
      if (its.some((word) => !isNumber(word))) name.push(its);
      if (/[([{\p{Pd}]/u.test(i % 2 > 0 ? part : '') && name.flat().some((it) => !empty(it))) break;
    }
    const last = name[name.length - 1] || [];
    // "PIN type": a kind of thing, at the end of the name and nowhere else.
    const isType = (word: string) => word === 'type' || word === 'types';
    const kinds = last.filter((word, i) => isType(word) && endsName(last, i)).length;
    return (
      all.filter(isType).length === kinds &&
      !all.some((word) => person.has(word) || (act.has(word) && !isType(word)))
    );
  };
  const { own } = words.form;
  const [ownCard, ownAccount, ownCredential, degree, note, pays, secretWord] = [
    own.card,
    own.account,
    own.credential,
    own.degree,
    own.note,
    [...own.pays, ...words.cardPay],
    own.secret,
  ].map(set);
  const [credentialNote, pinPlace, measured, measures] = [
    [...words.form.credentialDegree, ...own.note],
    words.form.pinClinic.filter((word) => word !== 'entry'),
    words.form.measured,
    words.form.measures,
  ].map(set);
  const allowed = phrases(words.form.allow);
  /** One thing of a name, by the words right beside it. */
  const isOneOther = (all: string[], start: number, end: number): boolean => {
    const thing = all.slice(start, end).join(' ');
    const name = thing.replace(/s$/, '');
    const last = all[start - 1] || '';
    const next = all[end] || '';
    const [before, after] = [all.slice(0, start), all.slice(end)];
    const rest = [...before, ...after];
    const holds = (list: Set<string>) => rest.some((word) => list.has(word));
    const notes = (list: Set<string>) => (word: string) => isNumber(word) || list.has(word);
    // "Study card number", never "Patient credit card number" or "Card number for the study".
    const isOwn = (list: Set<string>) => list.has(last) && after.every(notes(note)) && !holds(pays);
    if (name === 'card number') return isOwn(ownCard);
    if (name === 'account number') return isOwn(ownAccount);
    if (name === 'cvv' && holds(pays)) return false;
    // Nothing but filler, as "a" and "digits in", from one of these words to the thing.
    let from = start;
    while (from > 0 && empty(all[from - 1])) from -= 1;
    const follows = (phrase: string[]) =>
      all.some((_, i) => i < start && i + phrase.length >= from && at(all, phrase, i));
    // "Number of API keys" and "Number of digits in PIN", never "Number of the PIN".
    const many =
      thing !== name || before.slice(from).some((word) => /^(?:digit|character)s$/.test(word));
    if (many && follows(['number', 'of'])) return true;
    if (name === 'bank account') return /^types?$/.test(next);
    const isDated = (word: string) => empty(word) || recordWords.has(word) || word === 'and';
    // "Nurse credentials", "Credentials (MD, RN)", never "Staff credentials for REDCap".
    if (name === 'credential' && rest.every(notes(credentialNote)))
      return ownCredential.has(last) || /^types?$/.test(next) || after.some((it) => degree.has(it));
    return (
      // "Password ID" may be the password. "API key ID" is not the key.
      (isOther(all, start, end) && (next !== 'id' || name.endsWith('key'))) ||
      isRecorded(all.slice(start), 0, end - start) ||
      // "Date of last PIN", "Date code sent", and not "Date PIN" or "Date of birth PIN".
      (rest.length > 1 && isRecorded(all, start, end) && before.every(isDated)) ||
      (name === 'pin' && pinPlace.has(next)) ||
      (measured.has(name) && holds(measures)) ||
      (asked.has(name) && (has(all, askedOther) || follows(['enrolled']))) ||
      follows(['receive']) ||
      allowed.some((it) =>
        it.some((_, i) => i + end - start <= it.length && at(all, it, start - i))
      )
    );
  };
  const isAnotherThing = (given: string, things: string[]) => {
    // A mark parts two things as "and" does: "Date, PIN". "Y/N" and "cm/s" stay as they are.
    const all = split(
      lower(
        written(given)
          .replace(/[)\]}]/g, ' ')
          .replace(/[^\p{L}\p{N}\s'’/_-]|\n|\s-+|-+\s/gu, ' and ')
          .replace(/\/(\s*\p{L}{3})/gu, ' and $1')
      )
    );
    while (all[0] === 'and') all.shift();
    while (all[all.length - 1] === 'and') all.pop();
    const list = phrases(things).sort((a, b) => b.length - a.length);
    const isThing = (it: string[], start: number) =>
      it.every((word, i) => {
        const said = all[start + i];
        return said === word || (i === it.length - 1 && said === `${word}s`);
      });
    for (let i = 0; i < all.length; i += 1) {
      const thing = list.find((it) => isThing(it, i));
      if (thing ? !isOneOther(all, i, i + thing.length) : secretWord.has(all[i])) return false;
      if (thing) i += thing.length - 1;
    }
    return true;
  };

  /**
   * What a label names, without an aside and without what it is for: "Email" of "Email (we send a
   * code)" and of "Email to reset the password", "Code" of "Code from your email".
   */
  const headOf = (text: string) => {
    const all = tokens(text.split('\n')[0].replace(/[([（].*?[)\]）]/g, ' '));
    const end = all.findIndex((word, i) => i > 0 && purpose.has(word));
    return end > 0 ? all.slice(0, end) : all;
  };
  /**
   * It names a secret, so an email or a phone in it is only where that comes from. "Password
   * recovery email" names an email: the last word of a name is the thing.
   */
  const namesSecret = (text: string) => {
    const head = headOf(text);
    const thing = /^(?:.* )?(?:e ?mail(?: address)?|user ?name)$/.exec(head.join(' '));
    const links = (word: string) => filler.has(word) || nameLinks.has(word);
    if (thing && !head.slice(0, -1).some((word) => word !== 'e' && links(word))) return false;
    return (
      !!label(head.join(' ')) ||
      head.some(
        (word, i, all) =>
          (word !== 'security' && elsewhereNot.has(word)) ||
          (bareCode.has(word) && !codeOther.has(all[i - 1] || ''))
      )
    );
  };
  /** It speaks of a user name or an email address, be it in "Email PIN". */
  const mentionsWho = (text: string) =>
    whole(text, identityList) || /\b(?:user ?name\b|e-?mail)/i.test(text);
  const identity = (text: string) =>
    whole(text, identityList) || (mentionsWho(text) && !namesSecret(text));
  const needsSign = (text: string) => whole(text, needsSignList);
  const neutral = (text: string) => meaning(tokens(text)).every((word) => neutralWords.has(word));
  /** It only says what to choose: "Min. 12 chars", "Leave blank to keep current". */
  const rulesOnly = (text: string) => {
    const all = tokens(text);
    return (
      all.length > 1 &&
      (rulesTo.has(all[0]) || isNumber(all[0])) &&
      all.slice(1).every((word) => rulesRest.has(word) || rulesTo.has(word) || isNumber(word))
    );
  };
  const quiet = (text: string) => {
    if (neutral(text) || /^(?:x|\P{L})*$/iu.test(text) || rulesOnly(text)) return true;
    const all = tokens(text);
    return all.some(isNumber) && meaning(all).every((word) => placeWords.has(word));
  };
  const isReveal = (all: string[]) => revealList.some((phrase) => same(all, phrase));
  /** No name at all, or only an instruction: "", "*", "Enter 6 digits". "Type" and "User" are names. */
  const tells = (text: string) => {
    const all = asWritten(text).filter((word) => !tellsNote.has(word));
    const first = all[0] || '';
    const starts = tellsTo.has(first) || (isNumber(first) && (all.length > 1 || first.length > 3));
    return (
      all.length === 0 ||
      rulesOnly(text) ||
      (starts &&
        (all.length > 1 || !/^(?:type|input|insert|provide|write|paste)$/.test(first)) &&
        all.slice(1).every((word) => tellsRest.has(word) || isNumber(word)))
    );
  };
  /** Nothing, or only that it is the same thing again: "Repeat it", "New one", "Three digits". */
  const isRepeat = (text: string) => {
    const all = tokens(text).filter((word) => !tellsNote.has(word));
    return tells(text) || repeatsList.some((phrase) => same(all, phrase));
  };
  const isNothing = (text: string) => tokens(text).every((word) => tellsNote.has(word));
  /** `acuity` is what an unlabelled box is about. `field_7`, `confirm2` and `:r3:` say nothing. */
  const namesThing = (text: string) =>
    tokens(text.replace(/([\p{Ll}\p{N}])(\p{Lu})/gu, '$1 $2')).some(
      (word) =>
        /^\p{L}{3,}$/u.test(word) &&
        !filler.has(word) &&
        !placeWords.has(word) &&
        !nameNumbered.has(word) &&
        !repeatsList.some((phrase) => phrase.includes(word))
    );
  /** What stands beside a box and is no name of it: "*", "(required)", "Min. 8 characters", help. */
  const nameless = (text: string) => {
    const all = tokens(text);
    const said = all.filter((word) => !tellsNote.has(word));
    return (
      said.length === 0 ||
      rulesOnly(text) ||
      namelessList.some((phrase) => same(all, phrase) || same(said, phrase)) ||
      (all.length > 3 && /[.!。！]\s*$/.test(text) && !('weight' in (label(text) || {})))
    );
  };
  /** "Code", "Enter the number": a word that needs the page to say which. */
  const onlyCode = (text: string) => {
    const said = (word: string) => !tellsTo.has(word) && !tellsRest.has(word) && word !== 'new';
    const all = tokens(text).filter(said);
    return all.some((word) => word.length > 1) && all.every((word) => neutralWords.has(word));
  };
  const cardNumberHere = (text: string) =>
    whole(text, cardNumberWhole) ||
    whole(text, cardBox) ||
    /^\s*[\dx•*]{4}(?:[\s-]?[\dx•*]{4}){3}\s*$/i.test(text);
  /** The expiry, the code or the holder of a card; in a payment form also "Month" and "Code". */
  const cardRest = (text: string, pays: boolean) =>
    whole(text, cardRestList) ||
    (pays &&
      (whole(text, cardRestWhole) ||
        [tokens(text), nameTokens(text)].some((said) => has(said, cardRestList))));
  const elsewhere = (text: string) => {
    if (identity(text) || whole(text, expiryList)) return true;
    // "Phone number to receive a verification code", not "Code sent to your phone number".
    if (has(tokens(text), contact) && !namesSecret(text)) return true;
    const all = meaning(tokens(text.split('\n')[0].replace(/[([（].*?[)\]）]/g, ' ')));
    if (label(text) || all.some((word) => elsewhereNot.has(word))) return false;
    // "Recovery code for this month" and "Date and recovery code" ask for the code.
    if (weak.some(({ list }) => has(all, list.map(meaning)))) return false;
    if (all.some((word) => elsewhereSure.has(word))) return true;
    return (
      all.some((word) => elsewhereWords.has(word)) &&
      all.every((word) => elsewhereWords.has(word) || elsewhereWith.has(word))
    );
  };

  /** A heading or button that begins with one of `list`: "Log in to the study", never "Login audit". */
  const begins = (
    text: string,
    list: string[][],
    opens: (after: string[], phrase: string[]) => boolean
  ) => {
    const said = tokens(text);
    return list.some((phrase) => at(said, phrase, 0) && opens(said.slice(phrase.length), phrase));
  };
  /** What stands after the articles is an account, or nothing: "a new account", never "a sample". */
  const ofAccount = (after: string[]) => {
    const thing = after.find((word) => !articles.has(word) && !signInAfter.has(word));
    return !thing || accountThing.has(thing);
  };
  const anyAfter = (after: string[]) => !after.length || signInAfter.has(after[0]);
  /** "Log in to the study", "Create an account for the study"; not "Sign in for your visit". */
  const toEnter = (after: string[], phrase: string[]) =>
    ofAccount(after) ||
    (anyAfter(after) &&
      !articles.has(after[0]) &&
      (after[0] !== 'for' || (phrase.length > 1 && phrase.some((word) => accountThing.has(word)))));
  /**
   * "Reset password", "Change PIN", "Your new PIN", "Set pin code". A PIN is one in capitals or
   * with "code" after it, and any word that sets one will do, wherever it stands. A pin that is
   * neither is in a bone or on a map.
   */
  const setsSecret = (text: string) => {
    const [as, all] = [split(folded(text)), tokens(text)];
    const isPin = (word: string, i: number) =>
      /^PINs?$/.test(as[i]) || (word === 'pin' && all[i + 1] === 'code');
    return (
      (all.some(isPin) && all.some((word) => setsPin.has(word))) ||
      begins(text, setPassword, (after, phrase) => {
        const pin = phrase.indexOf('pin');
        return anyAfter(after) && (pin < 0 || as[pin] === 'PIN' || phrase.includes('code'));
      })
    );
  };
  /** "Register a sample", "Sample registration": what it takes in is no person. */
  const registersOther = (text: string) => {
    const said = tokens(text);
    const i = said.findIndex((word) => registration.has(word));
    const other = (word?: string) => !!word && !articles.has(word) && !accountThing.has(word);
    return (
      (i > 0 && other(said[i - 1])) ||
      signUp.some(
        (phrase) =>
          at(said, phrase, 0) &&
          !ofAccount(said.slice(phrase.length)) &&
          (articles.has(said[phrase.length]) || !signInAfter.has(said[phrase.length]))
      )
    );
  };
  /** The record is signed, not the person signed in: "Password to sign this form". */
  const isSignature = (text: string) => {
    const said = tokens(text);
    return said.some(
      (word, i) => signature.has(word) || (word === 'sign' && !signsOn.has(said[i + 1] || ''))
    );
  };

  const priced = (text: string) => /[$€£¥₹₩₺₽]\s?\d|\d\s?[$€£¥₹₩₺₽]/u.test(text);

  const formOf = (facts: FormFacts): FormVerdict => {
    const { boxes, buttons, headings, above, text } = facts;
    const typed = boxes.filter((box) => !box.other);
    const isQuiet = (box: FormBox) => box.labels.every(quiet);
    // Boxes without a name of their own, one after the other, are parts of one question.
    const questions = typed.filter((box, i) => i === 0 || !isQuiet(box)).length;
    const verdicts = typed.map((box) => box.labels.map(label));
    const anyLabel = (test: (said: string) => boolean) =>
      typed.some((box) => box.labels.some(test));
    const asksCard = (weight: string) =>
      verdicts.flat().some((it) => it?.kind === 'card' && 'weight' in it && it.weight === weight);
    /** A question of a study: neither a secret nor one of the things every form asks for. */
    const unknown = typed.filter(
      (box, i) =>
        !box.password &&
        !box.card &&
        !box.who &&
        !isQuiet(box) &&
        !verdicts[i].some((it) => it && it.kind !== 'topic') &&
        !box.labels.some((said) => elsewhere(said) || cardNumberHere(said))
    ).length;
    const few = unknown <= 3;
    const pressed = (list: string[][]) => buttons.some((said) => whole(said, list));
    const keeps = buttons.some((said) => saves.has(tokens(said)[0] || ''));
    const around = [...headings, above, text].join('\n');

    // A masked box is a password unless its name asks for something else, as "Maiden name" does.
    const asksPassword = (box: FormBox, i: number) =>
      !!box.password &&
      (isQuiet(box) ||
        box.labels.some(mentionsWho) ||
        verdicts[i].some((it) => it && 'weight' in it));
    const named = typed.filter(asksPassword).length;
    const unnamed = typed.filter(
      (box, i) =>
        box.password &&
        !asksPassword(box, i) &&
        !box.labels.some((said) => tokens(said).some((word) => elsewhereWords.has(word)))
    ).length;
    // "Login" on a password box is what it signs in to, not who.
    const someone = typed.some((box) => !box.password && (box.who || box.labels.some(identity)));
    const sets = [...buttons, ...headings].some(setsSecret);
    const other = !named && !unnamed && headings.some(registersOther);
    const presses = pressed(signIn) || (!other && pressed(signUp));
    const opens = headings.some(
      (said) =>
        begins(said, signIn, toEnter) ||
        // "Register" alone, over a Save button, is a register of samples.
        (begins(said, signUp, ofAccount) && !(keeps && !named && whole(said, signUp)))
    );
    const acts = presses || sets || (typed.length <= 12 && opens);
    const signs =
      !presses &&
      !sets &&
      [
        around,
        ...buttons,
        ...typed.filter((box) => box.password).flatMap((box) => box.labels),
      ].some(isSignature);
    const secrets = named + unnamed;
    const sends = buttons.some((said) => !isReveal(tokens(said)));
    const account =
      // However many questions it asks: a password box with a user name, another one, or an action.
      (named > 0 &&
        !signs &&
        (presses ||
          sets ||
          ((someone || secrets > 1 || opens) &&
            (!facts.window || (typed.length <= 12 && !keeps))))) ||
      (few &&
        // One password box is enough in a short form that sends it, unless it signs the record.
        ((secrets > 0 &&
          (someone || acts || secrets > 1 || sends) &&
          (signs ? unknown <= 1 && !keeps : named > 0 || acts || !keeps)) ||
          (someone && acts) ||
          (sets && questions <= 4) ||
          // "Customer number", beside a Log on button.
          (pressed(signIn) && (questions === 1 || anyLabel((said) => whole(said, signInId)))) ||
          // "Enter your user name and password to sign."
          (someone &&
            questions <= 3 &&
            sentences(around).some(
              (all) =>
                all.slice(0, 2).some((word) => ask.has(word)) &&
                strongIn(all, false).hit === passwordKind
            ))));

    const checks = questions <= 3 && pressed(provesList);
    const sent = checks || codeWasSent(around);
    const verify = questions <= 3 && typed.length <= 12 && verifies(around);

    const number = typed.some((box) => box.card) || asksCard('strong');
    const code = asksCard('weak');
    const security = anyLabel((said) => whole(said, cardCodeList));
    // The holder of an insurance card pays nothing.
    const studied = [around, ...typed.flatMap((box) => box.labels)].some((said) =>
      tokens(said).some((word) => cardStudy.has(word))
    );
    const valid = !studied && anyLabel((said) => whole(said, cardExpiry));
    const holder = !studied && anyLabel((said) => whole(said, cardHolder));
    const expires = valid || anyLabel((said) => whole(said, expiryList));
    const starts = (list: string[][]) =>
      // "Pay", "Pay $20", never "Pay grade".
      buttons.some((said) => {
        const all = tokens(said);
        return list.some((phrase) => at(all, phrase, 0) && all.slice(phrase.length).every(empty));
      });
    const pays = starts(payNow);
    const card =
      [...headings, above, ...buttons].some((said) => has(tokens(said), cardSaid)) ||
      headings.some((said) => whole(said, payTitle)) ||
      (!studied && anyLabel((said) => whole(said, cardBox)));
    // A ward orders tests and checks out samples: these buttons pay only beside money or a card.
    const buys = starts(orderList) || starts(payAmount);
    const costs = card || has(tokens(around), owed) || buttons.some(priced);
    const labels = typed.flatMap((box) => box.labels);
    const onlyCard = typed.every((box) =>
      box.labels.some((said) => cardNumberHere(said) || cardRest(said, true) || needsSign(said))
    );
    // "CVC" and an expiry date are also about a catheter and its box. The expiry of a card is
    // written "MM / YY", and every other box of its form is known.
    const ward = [...labels, ...headings, above].some((said) =>
      tokens(said).some((word) => cardWard.has(word))
    );
    const short = labels.some((said) =>
      /(?:^|[^\p{L}])mm\P{L}{0,3}yy(?![\p{L}\p{N}])/iu.test(said)
    );
    const costly = buys || priced(around) || buttons.some(priced);
    const checked = code && expires && (costly || (!ward && (short || onlyCard || unknown === 0)));
    const parts = [number, code || security, expires, holder].filter(Boolean).length;
    const payment =
      number ||
      pays ||
      security ||
      valid ||
      checked ||
      (code && card) ||
      (expires && (card || holder)) ||
      (buys && costs) ||
      (starts(payAmount) && anyLabel((said) => whole(said, amountList)));
    const paid =
      (pays && parts > 0) ||
      (parts > 1 && (number || security || card || checked) && typed.length <= 12 && !keeps);
    const name = typed.some(
      (box) =>
        box.labels.some(identity) && !box.labels.some((said) => /mail|courriel|correo/i.test(said))
    );
    const kind =
      paid || (few && payment) ? 'payment' : account ? 'account' : few && verify ? 'verify' : null;
    return {
      kind,
      signs:
        kind === 'account' || (few && (acts || (secrets > 0 && !signs) || name || sent || verify)),
      sent,
      card: number || (payment && (code || anyLabel(cardNumberHere))),
      pays: payment,
      holds: typed.some((box) => box.password) ? passwordKind : number ? 'card' : null,
    };
  };

  const asks = (box: AskedBox, find: () => FormVerdict): Asked | null => {
    const { labels, names = [] } = box;
    if (box.picked)
      return labels.some((said) => cardRest(said, true)) && find().card
        ? { kind: 'card', by: 'beside-card' }
        : null;
    const weighs = (it: WordVerdict | null, weight?: string) =>
      !!it && 'weight' in it && (!weight || it.weight === weight);
    const says = (it: WordVerdict | null | undefined): Asked | null =>
      it && 'weight' in it ? { kind: it.kind, by: 'says' } : null;
    const verdicts = labels.map(label);
    const own =
      says(verdicts.find((it) => weighs(it, 'strong'))) || says(description(box.description || ''));
    if (own) return own;
    // A program's name for a box counts where a person reads none, or only "Code" or "Number".
    // "1", "A." and "User" are the names of a question.
    const wordless = labels.every(tells);
    const unsaid = labels.every((text) => tells(text) || onlyCode(text));
    const given = names.map(name);
    const fits = (it: WordVerdict | null) => wordless || (unsaid && it?.kind === 'code');
    if (!verdicts.some((it) => it?.kind === 'topic')) {
      const named = says(given.find((it) => weighs(it, 'strong') && fits(it)));
      if (named) return named;
    }
    const form = find();
    const weakly = says(
      verdicts.find((it, i) => {
        if (!weighs(it)) return false;
        // "PWd" is a wall of the heart, "CVC" a line and "MFA" a scan until the form says more.
        return !needsSign(labels[i]) || (it?.kind === 'card' ? form.pays : form.signs);
      })
    );
    if (weakly && !box.postal) return weakly;
    const hinted = !box.postal && says(given.find((it) => weighs(it) && fits(it)));
    if (hinted) return hinted;
    if (box.fresh && wordless && names.some(isPassName)) return { kind: passwordKind, by: 'says' };
    if (verdicts.some((it) => it?.kind === 'bare-code') && form.sent)
      return { kind: 'code', by: 'says' };
    if (form.pays && labels.some(cardNumberHere)) return { kind: 'card', by: 'beside-card' };
    if (
      form.card &&
      (labels.some((said) => cardRest(said, form.kind === 'payment')) ||
        (wordless && names.some((said) => cardRest(said, true))))
    )
      return { kind: 'card', by: 'beside-card' };
    if (box.other || box.who) return null;
    const still = labels.every(quiet);
    const repeats = labels.every(isRepeat);
    const group = (still || repeats) && box.group ? box.group() : [];
    const shared = says(
      (still ? group : [])
        .filter((said) => !needsSign(said))
        .map(label)
        .find((it) => weighs(it))
    );
    if (shared) return shared;
    if (box.lines) return null;
    const isOtherName = names.some((text) => nameOther.has(nameTokens(text).pop() || ''));
    // "Repeat it" beside a password, "Three digits" beside a card number, in a form of any length.
    const isNamed = isOtherName || (labels.every(isNothing) && names.some(namesThing));
    if (box.fresh && form.holds && repeats && !isNamed && !group.some(elsewhere))
      return form.holds === 'card'
        ? { kind: 'card', by: 'beside-card' }
        : { kind: passwordKind, by: 'account' };
    // Fail closed: in these forms a box is protected unless it is plainly something else.
    if (!form.kind) return null;
    // "PWd" stays the wall of a heart in the form of a payment.
    if (form.kind === 'payment' && labels.some(needsSign)) return null;
    const said = labels.find((text) => !quiet(text));
    const plainly = said ? elsewhere(said) : isOtherName || group.some(elsewhere);
    if (plainly) return null;
    const KIND = { account: 'password', verify: 'code', payment: 'card' } as const;
    return { kind: KIND[form.kind], by: form.kind };
  };

  return {
    label,
    description,
    name,
    codeWasSent,
    otherSubject: (text) => tokens(text).some((word) => elsewhereSure.has(word)),
    identity,
    formOf,
    asks,
    reveal: (text) => {
      const all = tokens(text);
      if (!isReveal(all)) return null;
      return strongIn(all, false).hit === passwordKind ? 'password' : 'any';
    },
    quiet,
    nameless,
    form: (text) => form(text),
    drawn: (text) => form(text, true),
    isPlainName,
    isAnotherThing,
    nameWords: (text) =>
      text.length > LONGEST_NAME
        ? ''
        : camelWords(text)
            .map((word) => word.replace(/^(\p{L}+)(\p{N}+)$/u, '$1 $2'))
            .join(' '),
  };
}
