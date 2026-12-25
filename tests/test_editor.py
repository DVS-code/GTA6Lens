# SPDX-License-Identifier: GPL-3.0-or-later
"""The Synthesizer page, used the way a person does: keys, mouse and buttons
against the stand-in game. No window is ever shown (offscreen)."""
import os
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent), str(HERE)]
import numpy as np
from PySide6.QtCore import QEvent, QPoint, QPointF, Qt
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication

from fakegame import FakeGame
from gta6lens import camlink, curves, director, editor_ui, export, geom, scene, timeline

app = QApplication.instance() or QApplication([])


class Picture:
    alive = True

    def __init__(self, *_):
        self.n = 0

    def start(self):
        return True

    def latest(self):
        self.n += 1
        return self.n, np.zeros((54, 96, 4), np.uint8), 0.0

    def close(self):
        self.alive = False


class EditorTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        p = mock.patch.object(scene, "folder", lambda: Path(self.tmp.name))
        p.start()
        self.game = FakeGame()
        self.game.drive((0.0, 0.0, 1.0))
        self.game.refresh()
        self.d = director.Director(lambda: self.game.link, autosave=False)
        self.page = editor_ui.EditorPage(self.d, export.Exporter(self.d))
        self.page.preview.make_picture = Picture
        self.page.isActiveWindow = lambda: True              # there is no window manager here
        self.page.resize(1316, 860)
        self.page.show()
        self.go(60)

        def end():
            self.page.close()
            self.d.close()
            self.game.close()
            p.stop()
            self.tmp.cleanup()
        self.addCleanup(end)

    def go(self, ms):
        end = time.perf_counter() + ms / 1000
        while time.perf_counter() < end:
            self.game.refresh()
            app.processEvents()
            time.sleep(0.002)

    def look_from(self, x, y=0.0):
        v = self.game.view
        v.pos[:], v.rot[:], v.fov = (x, y, 1.0), (0.0, 0.0, 0.0), 50.0

    def press(self, key, mod=Qt.NoModifier):
        QTest.keyClick(self.page, key, mod)

    def two_clips(self):
        with self.d.edit() as s:
            q = geom.q_from_angles(0, 0, 0)
            a, _ = s.add_view((0, 0, 1), q, 50.0)
            s.add_view((4, 0, 1), q, 50.0, clip=a, at=2.0)
            s.add_view((8, 0, 1), q, 50.0, clip=a, at=4.0)
            b, _ = s.add_view((0, 9, 1), q, 40.0)
        self.page.timeline_fit()
        self.go(20)
        return a, b

    def at(self, t, y):
        return QPoint(round(self.page.timeline.x(t)), y)

    def drag(self, start, end, widget=None):
        widget = widget or self.page.timeline
        QTest.mousePress(widget, Qt.LeftButton, Qt.NoModifier, start)
        for i in range(1, 6):
            e = start + (end - start) * i / 5
            QTest.mouseMove(widget, QPoint(e))
            self.go(5)
        QTest.mouseRelease(widget, Qt.LeftButton, Qt.NoModifier, end)

    # ---- a first camera move
    def test_k_k_space(self):
        for x in (0.0, 5.0):
            self.look_from(x)
            self.press(Qt.Key_K)
        self.assertEqual(len(self.d.scene.clips[0].keys), 2)
        self.assertEqual(self.page.sel, ("clip", self.d.scene.clips[0].id))
        self.press(Qt.Key_Space)
        self.go(80)
        self.assertTrue(self.d.playing)
        self.press(Qt.Key_Space)
        self.assertFalse(self.d.playing)

    # ---- the two old bugs
    def test_a_key_never_stays_stuck(self):
        for let_go in (lambda: app.sendEvent(self.page, QEvent(QEvent.WindowDeactivate)),
                       lambda: app.sendEvent(app, QEvent(QEvent.ApplicationDeactivate)),
                       lambda: self.page.hide(),
                       lambda: setattr(self.page, "isActiveWindow", lambda: False)):
            self.page.show()
            self.page.isActiveWindow = lambda: True
            QTest.keyPress(self.page, Qt.Key_W)
            self.go(120)
            self.assertEqual(self.d._move, (0.0, 1.0, 0.0))
            let_go()
            self.go(60)
            self.assertEqual(self.d._move, (0.0, 0.0, 0.0))
        self.page.isActiveWindow = lambda: True

    def test_the_camera_stays_where_you_flew_after_the_timeline(self):
        self.two_clips()
        QTest.mouseClick(self.page.timeline, Qt.LeftButton, Qt.NoModifier, self.at(2.0, 10))
        self.assertAlmostEqual(self.d.playhead, 2.0, delta=0.02)
        self.go(40)
        self.assertAlmostEqual(self.game.camera()[1][0], 4.0, delta=0.1)
        QTest.keyPress(self.page, Qt.Key_D)                   # flies on from that view, not from an older one
        self.go(30)
        self.assertAlmostEqual(self.d.free["pos"][0], 4.0, delta=0.3)
        self.go(300)
        QTest.keyRelease(self.page, Qt.Key_D)
        self.go(500)
        there = self.d.free["pos"][0]
        self.assertGreater(there, 4.1)
        self.go(150)
        self.assertAlmostEqual(self.d.free["pos"][0], there, delta=0.05)

    def test_typing_does_not_fly(self):
        self.page.name.setFocus()
        app.setActiveWindow(self.page)
        self.page.name.setFocus()
        self.assertTrue(self.page._typing())
        QTest.keyClicks(self.page.name, "wasd k")
        self.go(30)
        self.assertEqual(self.page.name.text(), "wasd k")
        self.assertIsNone(self.d.free)
        self.assertEqual(self.d.scene.clips, [])
        QTest.keyClick(self.page.name, Qt.Key_Return)
        self.assertEqual(self.d.scene.name, "wasd k")
        self.assertFalse(self.page._typing())

    def test_shift_is_fast_ctrl_is_slow_and_ctrl_s_saves(self):
        QTest.keyPress(self.page, Qt.Key_W)
        QTest.keyPress(self.page, Qt.Key_Shift, Qt.ShiftModifier)
        self.assertEqual(self.d._pace, 4.0)
        QTest.keyRelease(self.page, Qt.Key_Shift)
        QTest.keyPress(self.page, Qt.Key_Control, Qt.ControlModifier)
        self.assertEqual(self.d._pace, 0.25)
        QTest.keyRelease(self.page, Qt.Key_Control)
        QTest.keyRelease(self.page, Qt.Key_W)
        self.two_clips()
        self.press(Qt.Key_S, Qt.ControlModifier)
        self.assertEqual(self.d._move, (0.0, 0.0, 0.0))
        self.assertEqual([p.name for p in scene.saved()], ["Untitled.json"])

    # ---- the timeline
    def test_trim_move_and_split(self):
        a, b = self.two_clips()
        y = timeline.TRACK_Y + 28
        self.drag(self.at(4.0 + b.length, y) - QPoint(3, 0), self.at(4.0 + b.length + 1.5, y))
        self.assertAlmostEqual(b.length, 4.5, delta=0.15)
        self.assertEqual(len(self.d._undo), 2)                  # one drag, one step
        self.drag(self.at(1.0, y), self.at(7.0, y))
        self.assertEqual([c.id for c in self.d.scene.clips], [b.id, a.id])
        self.press(Qt.Key_Z, Qt.ControlModifier)
        self.assertEqual([c.id for c in self.d.scene.clips], [a.id, b.id])
        self.d.seek(1.0)
        self.press(Qt.Key_B, Qt.ControlModifier)
        self.assertEqual(len(self.d.scene.clips), 3)
        self.assertAlmostEqual(self.d.scene.clips[0].length, 1.0)
        self.assertEqual(self.page.sel, ("clip", self.d.scene.clips[1].id))
        self.press(Qt.Key_Delete)
        self.assertEqual(len(self.d.scene.clips), 2)

    def test_a_view_is_dragged_and_deleted(self):
        a, _ = self.two_clips()
        y = timeline.TRACK_Y + timeline.TRACK_H - 11
        self.page.timeline.snap = False
        self.drag(self.at(2.0, y), self.at(3.0, y))
        self.assertAlmostEqual(a.keys[1].t, 3.0, delta=0.06)
        self.assertEqual(self.page.sel, ("key", a.id, 1))
        self.press(Qt.Key_Delete)
        self.assertEqual(len(a.keys), 2)
        self.assertEqual(self.page.sel, ("clip", a.id))

    def test_the_square_between_two_clips_is_their_transition(self):
        _, b = self.two_clips()
        QTest.mouseClick(self.page.timeline, Qt.LeftButton, Qt.NoModifier, self.at(4.0, timeline.TRACK_Y + 29))
        self.assertEqual(self.page.sel, ("join", b.id))
        seg = self.page.inspector.findChildren(editor_ui.w.Segments)[0]
        seg.group.button(1).click()
        self.assertEqual((b.into, b.into_time), (scene.GLIDE, 1.0))
        self.go(50)
        self.press(Qt.Key_Delete)
        self.assertEqual(b.into, scene.CUT)

    # ---- the inspector
    def test_speed_presets_and_undo_show(self):
        a, _ = self.two_clips()
        self.page.select(("clip", a.id))
        hero = next(b for b in self.page.inspector.findChildren(editor_ui.w.CurveButton) if b.name == "Hero")
        hero.click()
        self.assertEqual(a.speed, curves.PRESETS["Hero"])
        self.assertNotAlmostEqual(a.length, 4.0, delta=0.05)
        self.press(Qt.Key_Z, Qt.ControlModifier)
        self.go(300)
        self.assertEqual(self.d.scene.clips[0].speed, curves.FLAT)
        shown = {b.name for b in self.page.inspector.findChildren(editor_ui.w.CurveButton) if b.isChecked() and not b.isHidden()}
        self.assertEqual(shown, {"Normal"})

    def test_the_inspector_leaves_with_what_it_shows(self):
        a, _ = self.two_clips()
        self.page.select(("clip", a.id))
        self.press(Qt.Key_Z, Qt.ControlModifier)               # the clip itself is undone
        self.go(300)
        self.assertIsNone(self.page.sel)

    # ---- things from the game
    def test_a_prop_is_found_added_and_nudged(self):
        self.look_from(0.0)
        self.page.library.open(1)
        shelf = self.page.library.shelves[0]
        shelf.find.setText("lounge")
        self.assertGreater(len(shelf.model.rows), 0)
        shelf.list.setCurrentIndex(shelf.model.index(0))
        shelf.button.click()
        a = self.d.scene.actors[0]
        self.assertEqual((a.kind, self.page.sel), ("prop", ("actor", a.id)))
        before = a.marks[0].pos
        self.page.nudge(a, (0, 1, 0, 0))
        self.assertAlmostEqual(a.marks[0].pos[1] - before[1], 0.25, places=5)
        shelf.set_here({int(shelf.model.rows[0][0], 16)})
        self.assertEqual(len(shelf.model.rows), 1)
        self.assertIn("elsewhere", shelf.count.text())

    def test_says_why_the_game_keeps_its_camera(self):
        self.look_from(3.0)
        self.page.key()
        self.d.show()
        self.go(100)
        self.assertEqual(self.d.waiting(), "")
        self.game.block.state, self.game.block.reason = 2, 7
        self.go(100)
        self.assertEqual(self.d.waiting(), "")                    # a change takes a moment
        self.go(700)
        self.assertIn("Drive or walk", self.page.preview._status())
        self.game.block.state, self.game.block.reason = 1, 0
        self.go(50)
        self.assertEqual(self.d.waiting(), "")

    def test_the_picture_shows_as_soon_as_it_comes(self):
        class Still(Picture):
            def latest(self):
                return self.n, np.full((54, 96, 4), self.n, np.uint8), 0.0

        see = self.page.preview
        see.stop()
        see.make_picture, see._try_at = Still, 0.0
        self.go(80)
        self.page.timer.stop()                                    # only the capture's own word counts now
        source = see.source
        for n in (5, 6, 7):
            source.n = n
            threading.Thread(target=source.on_frame).start()      # from another thread, like the capture
            self.go(40)
            self.assertEqual(see.number, n)
            self.assertEqual(see.frame.pixelColor(3, 3).red(), n)
        self.assertEqual(see.FPS, 60)

    def test_every_car_spot_makes_a_shot(self):
        car = self.page.library.car
        self.assertEqual(set(car.SPOTS), set(director.SEATS) | set(director.MOUNTS))
        self.assertEqual(set(car.TIPS), set(car.SPOTS))
        car.resize(236, 264)
        for name in car.SPOTS:
            self.game.refresh()                       # it goes stale after half a second
            QTest.mouseClick(car, Qt.LeftButton, Qt.NoModifier, car.spot(name).toPoint())
            clip = self.d.scene.clip(self.d.current)
            self.assertEqual((clip.name, clip.space), (name, "car"))
            self.assertEqual(car.near(car.label_rect(name).center()), name)

    def test_a_person_dances(self):
        with self.d.edit() as s:
            a = s.add_actor("ped", "11" * 8, "Annabelle", (0, 5, 1), 0.0)
        self.page.select(("actor", a.id))
        combos = [c for c in self.page.inspector.findChildren(editor_ui.w.Combo)]
        group = next(c for c in combos if c.findText("Dances") >= 0)
        group.setCurrentIndex(group.findText("Dances"))
        group.activated.emit(group.currentIndex())
        self.assertEqual(len(a.acts), 1)
        self.go(40)
        self.assertEqual(self.game.wants[0].anim_clip, a.acts[0].clip)

    def test_the_world(self):
        lib = self.page.library
        lib.open(4)
        lib.time_on.click()
        lib.time.bar.setValue(20 * 60)
        lib.weather.setCurrentIndex(1)
        lib.weather.activated.emit(1)
        self.go(40)
        self.assertEqual((self.game.head.clock, self.game.head.weather), (1200, 0x614A1F91))

    # ---- the rest
    def test_the_phone_films_the_scene(self):
        self.two_clips()
        self.page.who.group.button(1).click()
        self.press(Qt.Key_Space)
        self.go(80)
        self.assertTrue(self.d.playing)
        self.assertFalse(self.d.driving)

    def test_leaving_the_page_gives_the_camera_back(self):
        self.two_clips()
        with self.d.edit() as s:
            s.add_actor("prop", "11" * 8, "Chair", (0, 5, 1), 0.0)
        self.press(Qt.Key_Home)
        self.go(50)
        self.assertTrue(self.d.driving)
        self.assertEqual(self.game.head.count, 1)
        self.page.hide()
        self.go(50)
        self.assertEqual(self.game.head.count, 0)             # and the cast is gone too
        self.assertFalse(self.d.driving)
        self.assertFalse(self.page.preview.source and self.page.preview.source.alive)
        self.page.show()
        self.go(50)
        self.assertEqual(self.game.head.count, 1)

    def test_new_and_open_keep_unsaved_work(self):
        self.two_clips()
        self.page.new()
        self.assertEqual(self.d.scene.clips, [])
        self.two_clips()
        self.page.new()
        self.assertEqual(sorted(p.stem for p in scene.saved()), ["Untitled", "Untitled 2"])
        self.page.open_file(Path(self.tmp.name) / "Untitled.json")
        self.assertEqual(len(self.d.scene.clips), 2)

    def test_the_picture_follows_the_hand(self):
        self.look_from(0.0)
        self.drag(QPoint(300, 200), QPoint(400, 200), self.page.preview)
        self.go(400)
        self.assertGreater(self.d.free["yaw"], 0.05)            # pulled right: the view turns left

    def test_the_export_window(self):
        self.page.open_export()
        box = self.page._dialog
        box.cards[export.SPHERE].click()
        self.assertFalse(box.size_row.isHidden())
        box.cards[export.VIDEO].click()
        self.assertTrue(box.size_row.isHidden())
        box.go.click()
        self.assertIn("add a shot", box.hint.text())
        box.close()


if __name__ == "__main__":
    unittest.main()
