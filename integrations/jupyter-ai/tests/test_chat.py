"""What a person sees in a Biorouter chat in JupyterLab, against a fake agent."""

import asyncio
import unittest
from unittest.mock import patch

from jupyterlab_chat.models import NewMessage

from support import PERSON, PersonaTestCase

from jupyter_ai_acp_client.default_acp_client import JaiAcpClient
from jupyter_ai_biorouter.client import AgentStopped
from jupyter_ai_biorouter.persona import WAITING


class ReopenedChat(PersonaTestCase):
    async def test_replayed_text_is_not_written_again(self):
        persona = self.open_chat(saved_session="saved")
        await asyncio.wait_for(persona.get_session_response(), 30)
        await asyncio.sleep(0.3)

        self.assertEqual(self.shown(persona), [])
        self.assertFalse(self.typing(persona))
        self.assertEqual(len(self.log("session/load")), 1)
        self.assertEqual([c.name for c in persona.acp_slash_commands], ["compact"])

    async def test_the_first_reply_after_a_reload_is_shown_in_full(self):
        persona = self.open_chat(saved_session="saved")
        await self.finish(self.say(persona, "hello"))

        self.assertEqual("".join(self.shown(persona)), "reply to hello. ")
        self.assertFalse(self.typing(persona))

    async def test_a_replay_that_ends_just_after_the_answer_is_left_out(self):
        persona = self.open_chat()
        client = await persona.get_client()
        await persona.get_session_id()
        shown = []

        async def the_rest():
            for number in range(10):
                await asyncio.sleep(0)
                await client.session_update("saved", number)

        async def answer(*_):
            answer.rest = asyncio.create_task(the_rest())

        async def show(_, session_id, update):
            shown.append(update)

        with (
            patch.object(JaiAcpClient, "load_session", answer),
            patch.object(JaiAcpClient, "session_update", show),
        ):
            await client.load_session(persona, "saved")
            await answer.rest
            self.assertEqual(shown, [])
            await client.session_update("saved", "later")
        self.assertEqual(shown, ["later"])

    async def test_what_biorouter_says_after_the_reload_is_shown(self):
        (self.folder / "say-after-load").touch()
        persona = self.open_chat(saved_session="saved")
        await self.until(lambda: self.shown(persona), "a message after the load")
        self.assertEqual(self.shown(persona), ["one tool did not start. "])


class MessageDuringATurn(PersonaTestCase):
    def go_on(self):
        (self.folder / "go-on").touch()

    async def start_a_long_reply(self, persona) -> asyncio.Task:
        turn = self.say(persona, "hold")
        await self.until(lambda: self.shown(persona) == ["first part, "], "a reply")
        return turn

    async def test_it_waits_and_the_running_reply_stays_visible(self):
        persona = self.open_chat()
        first = await self.start_a_long_reply(persona)
        second = self.say(persona, "next")
        await asyncio.sleep(0.2)
        self.assertEqual(self.prompts(), ["hold"])
        self.assertTrue(self.typing(persona))
        self.go_on()
        await self.finish(first, second)

        self.assertEqual(
            self.shown(persona),
            ["first part, second part. ", WAITING, "reply to next. "],
        )
        self.assertEqual(self.prompts(), ["hold", "next"])
        self.assertFalse(self.typing(persona))

    async def test_waiting_is_said_once_for_each_running_turn(self):
        persona = self.open_chat()
        first = await self.start_a_long_reply(persona)
        others = [self.say(persona, "two"), self.say(persona, "three")]
        await asyncio.sleep(0.1)
        self.assertEqual(self.shown(persona).count(WAITING), 1)
        self.go_on()
        await self.finish(first, *others)

        self.assertEqual(self.prompts(), ["hold", "two", "three"])

    async def test_an_open_approval_card_stays_open(self):
        persona = self.open_chat()
        first = self.say(persona, "ask")
        await self.until(lambda: self.has_open_card(persona), "an approval card")
        second = self.say(persona, "next")
        await asyncio.sleep(0.2)
        client = await persona.get_client()
        session = await persona.get_session_id()
        self.assertTrue(client.resolve_permission(session, "call-1", "allow"))
        await self.finish(first, second)

        self.assertIn("answer: allow. ", "".join(self.shown(persona)))
        self.assertIn("reply to next. ", self.shown(persona))

    async def test_stop_ends_the_running_turn_and_the_waiting_message_runs(self):
        persona = self.open_chat()
        first = await self.start_a_long_reply(persona)
        second = self.say(persona, "next")
        await asyncio.sleep(0.1)
        client = await persona.get_client()
        await client.stop_streaming(await persona.get_session_id())
        await self.finish(first, second)

        shown = self.shown(persona)
        self.assertEqual(shown, ["first part, ", WAITING, "reply to next. "])
        self.assertEqual(len(self.log("session/cancel")), 1)


class StoppedProcess(PersonaTestCase):
    async def test_a_turn_ends_and_the_next_message_starts_biorouter_again(self):
        persona = self.open_chat()
        await self.finish(self.say(persona, "hello"))
        session = await persona.get_session_id()
        await self.finish(self.say(persona, "die"))

        self.assertIn("stopped before this reply was finished", self.shown(persona)[-1])
        # A process that is killed cannot end the commands it started.
        self.assertIn("a command may still be running", self.shown(persona)[-1])
        self.assertFalse(self.typing(persona))

        await self.finish(self.say(persona, "again"))
        self.assertEqual(self.shown(persona)[-1], "reply to again. ")
        self.assertEqual(len(self.log("start")), 2)
        loads = [entry["params"]["sessionId"] for entry in self.log("session/load")]
        self.assertEqual(loads, [session])
        # The lost message is not sent again: its steps may already have run.
        self.assertEqual(self.prompts(), ["hello", "die", "again"])
        self.assertNotIn("old reply", "".join(self.shown(persona)))

    async def test_every_chat_works_again_on_one_new_process(self):
        one, two = self.open_chat(), self.open_chat()
        await self.finish(self.say(one, "a"), self.say(two, "b"))
        await self.finish(self.say(one, "die"))
        idle = list(self.shown(two))
        await self.finish(self.say(one, "c"), self.say(two, "d"))

        self.assertEqual(self.shown(one)[-1], "reply to c. ")
        self.assertEqual(self.shown(two)[-1], "reply to d. ")
        self.assertEqual(len(self.log("start")), 2)
        # A chat with nothing running is told when it is used again, once.
        self.assertEqual(idle, ["reply to b. "])
        notes = [body for body in self.shown(two) if "started again" in body]
        self.assertEqual(len(notes), 1)
        self.assertFalse(any("started again" in body for body in self.shown(one)))

    async def test_an_open_card_closes_when_the_process_stops(self):
        persona = self.open_chat()
        turn = self.say(persona, "ask")
        await self.until(lambda: self.has_open_card(persona), "an approval card")
        client = await persona.get_client()
        (await persona.get_agent_subprocess()).kill()
        await self.finish(turn)

        session = await persona.get_session_id()
        self.assertFalse(client.resolve_permission(session, "call-1", "allow"))
        self.assertFalse(self.has_open_card(persona))
        self.assertEqual([c["status"] for c in self.cards(persona)], ["failed"])

    async def test_a_process_that_stops_as_a_message_is_sent_is_noticed(self):
        persona = self.open_chat()
        await self.finish(self.say(persona, "hello"))
        (await persona.get_agent_subprocess()).kill()
        await self.finish(self.say(persona, "again"))
        # Either the exit was seen in time, or the person is told about it.
        self.assertRegex(
            self.shown(persona)[-1],
            "^reply to again|stopped before this reply was finished",
        )
        await self.finish(self.say(persona, "third"))
        self.assertEqual(self.shown(persona)[-1], "reply to third. ")

    async def test_a_lost_connection_counts_as_a_stop_only_if_the_process_ended(self):
        persona = self.open_chat()
        await self.finish(self.say(persona, "hello"))
        client = await persona.get_client()

        async def send():
            raise ConnectionResetError("Connection lost")

        with self.assertRaises(ConnectionResetError):
            await client._or_stopped(send())
        (await persona.get_agent_subprocess()).kill()
        with self.assertRaises(AgentStopped):
            await client._or_stopped(send())

    async def test_a_process_that_cannot_start_is_reported_and_tried_again(self):
        flag = self.folder / "exit-at-start"
        flag.touch()
        persona = self.open_chat()
        await self.finish(self.say(persona, "hello"))
        self.assertIn("could not start", self.shown(persona)[-1])
        self.assertIn("terminal that runs JupyterLab", self.shown(persona)[-1])
        self.assertIn("Send a message to start it again", self.shown(persona)[-1])

        flag.unlink()
        await self.finish(self.say(persona, "again"))
        self.assertEqual(self.shown(persona)[-1], "reply to again. ")

    async def test_a_chat_opened_after_the_process_stopped_starts_a_new_one(self):
        first = self.open_chat()
        await self.finish(self.say(first, "die"))
        second = self.open_chat()
        await self.finish(self.say(second, "hello"))

        self.assertEqual(self.shown(second), ["reply to hello. "])

    async def test_closing_a_chat_never_signals_a_process_that_already_ended(self):
        persona = self.open_chat()
        await self.finish(self.say(persona, "die"))
        with patch("os.killpg") as killpg:
            await asyncio.wait_for(persona.shutdown(), 30)
        killpg.assert_not_called()

    async def test_closing_the_last_chat_ends_the_process_without_a_message(self):
        persona = self.open_chat()
        await self.finish(self.say(persona, "hello"))
        process = await persona.get_agent_subprocess()
        await asyncio.wait_for(persona.shutdown(), 10)

        self.assertIsNotNone(process.returncode)
        self.assertEqual(self.shown(persona), ["reply to hello. "])


class EarlierSessionNotOpened(PersonaTestCase):
    async def test_the_chat_says_so_once_with_the_reason(self):
        (self.folder / "refuse-load").touch()
        persona = self.open_chat(saved_session="saved")
        persona.ychat.add_message(NewMessage(body="an earlier note", sender=PERSON))
        await self.finish(self.say(persona, "hello"))
        await self.finish(self.say(persona, "more"))

        notes = [body for body in self.shown(persona) if "could not be opened" in body]
        self.assertEqual(len(notes), 1)
        self.assertIn("the notes tool did not start", notes[0])
        self.assertEqual(self.shown(persona)[-1], "reply to more. ")
        self.assertIn("an earlier note", self.prompts()[0])


if __name__ == "__main__":
    unittest.main()
