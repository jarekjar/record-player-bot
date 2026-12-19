import asyncio
import unittest
from types import SimpleNamespace

from recordplayer.discord_bot import BotService


class Message:
    def __init__(self, embed):
        self.embeds = [embed]

    async def edit(self, embed):
        self.embeds.append(embed)


class Channel:
    name = "music"

    def __init__(self):
        self.messages = []

    async def send(self, embed):
        self.messages.append(Message(embed))
        return self.messages[-1]


def song(title):
    return {"title": title, "artist": "Joe Satriani", "album": "", "art": ""}


class PostsTest(unittest.TestCase):
    def play(self, post_songs):
        bot = BotService(SimpleNamespace(), None)
        channel, statuses = Channel(), []

        async def change_presence(activity):
            statuses.append((activity.name, activity.state))

        bot.bot = SimpleNamespace(get_channel=lambda _: channel, change_presence=change_presence)
        bot.announce_id, bot.post_songs = "1", post_songs

        async def run():
            bot.album = {"id": "1", "title": "Surfing with the Alien", "artist": "Joe Satriani", "art": "http://x/a.jpg"}
            await bot._show_album()
            for title in ("Ice 9", "Crushing Day", "Crushing Day"):
                bot.song = song(title)
                await bot._show_song()

        asyncio.run(run())
        return channel.messages, statuses

    def test_one_post_follows_the_songs(self):
        messages, statuses = self.play(post_songs=False)
        self.assertEqual([[e.title for e in m.embeds] for m in messages],
                         [["Surfing with the Alien", "Ice 9", "Crushing Day"]])
        last = messages[0].embeds[-1]
        self.assertEqual(last.description, "Joe Satriani\nSurfing with the Alien")
        self.assertEqual(last.image.url, "http://x/a.jpg")
        self.assertEqual(statuses[-1], ("Spinning Crushing Day — Joe Satriani", "Surfing with the Alien"))

    def test_a_post_per_song(self):
        messages, _ = self.play(post_songs=True)
        self.assertEqual([[e.title for e in m.embeds] for m in messages],
                         [["Surfing with the Alien", "Ice 9"], ["Crushing Day"]])


if __name__ == "__main__":
    unittest.main()
