import 'package:flutter/material.dart';
import 'package:flutter_hbb/common/widgets/setting_widgets.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';

class _FakeBridge extends Fake implements RustdeskImpl {
  @override
  String translate(
          {required String name, required String locale, dynamic hint}) =>
      name;
}

void main() {
  setUpAll(() {
    platformFFI.setBindingForTesting(_FakeBridge());
  });

  testWidgets(
      'More FPS checkbox unlocks 5..500 range and unchecking clamps safely to 120',
      (WidgetTester tester) async {
    double? lastFps;

    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 600,
            child: customImageQualityWidget(
              initQuality: 100,
              initFps: 120,
              setQuality: (_) {},
              setFps: (v) => lastFps = v,
              showFps: true,
              showMoreQuality: true,
              showMoreFps: true,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final sliders = find.byType(Slider);
    final checkboxes = find.byType(Checkbox);
    expect(sliders, findsNWidgets(2));
    expect(checkboxes, findsNWidgets(2));
    final bitrateRect = tester.getRect(sliders.at(0));
    final fpsRect = tester.getRect(sliders.at(1));
    expect(fpsRect.left, bitrateRect.left);
    expect(fpsRect.width, bitrateRect.width);
    expect(tester.widget<Slider>(sliders.at(1)).max, kMaxFps);
    expect(tester.widget<Slider>(sliders.at(1)).value, 120);

    await tester.tap(checkboxes.at(1));
    await tester.pumpAndSettle();
    expect(tester.widget<Slider>(sliders.at(1)).max, kMaxMoreFps);
    expect(tester.widget<Slider>(sliders.at(1)).divisions, isNull);

    final sliderBox = tester.getRect(sliders.at(1));
    await tester.drag(sliders.at(1), Offset(sliderBox.width, 0));
    await tester.pump(const Duration(milliseconds: 1100));
    expect(tester.widget<Slider>(sliders.at(1)).value, kMaxMoreFps);
    expect(find.text('500'), findsOneWidget);
    expect(lastFps, 500);

    await tester.tap(checkboxes.at(1));
    await tester.pump(const Duration(milliseconds: 1100));
    expect(tester.widget<Slider>(sliders.at(1)).max, kMaxFps);
    expect(tester.widget<Slider>(sliders.at(1)).value, kMaxFps);
    expect(lastFps, kMaxFps);
  });

  testWidgets('Init with saved 360 FPS pre-checks More FPS without clamping',
      (WidgetTester tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 600,
            child: customImageQualityWidget(
              initQuality: 100,
              initFps: 360,
              setQuality: (_) {},
              setFps: (_) {},
              showFps: true,
              showMoreQuality: true,
              showMoreFps: true,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final sliders = find.byType(Slider);
    final checkboxes = find.byType(Checkbox);
    expect(tester.widget<Checkbox>(checkboxes.at(1)).value, isTrue);
    expect(tester.widget<Slider>(sliders.at(1)).max, kMaxMoreFps);
    expect(tester.widget<Slider>(sliders.at(1)).value, 360);
    expect(find.text('360'), findsOneWidget);
  });

  testWidgets('Settings page hides FPS More checkbox and keeps sliders aligned',
      (WidgetTester tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 600,
            child: customImageQualityWidget(
              initQuality: 100,
              initFps: 120,
              setQuality: (_) {},
              setFps: (_) {},
              showFps: true,
              showMoreQuality: true,
              showMoreFps: false,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final sliders = find.byType(Slider);
    expect(sliders, findsNWidgets(2));
    expect(find.byType(Checkbox), findsOneWidget);
    expect(tester.getRect(sliders.at(1)).width,
        tester.getRect(sliders.at(0)).width);
    expect(tester.widget<Slider>(sliders.at(1)).max, kMaxFps);
  });

  testWidgets('Relay/legacy peer keeps sliders aligned with no More checkboxes',
      (WidgetTester tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 600,
            child: customImageQualityWidget(
              initQuality: 100,
              initFps: 120,
              setQuality: (_) {},
              setFps: (_) {},
              showFps: true,
              showMoreQuality: false,
              showMoreFps: false,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final sliders = find.byType(Slider);
    expect(sliders, findsNWidgets(2));
    expect(find.byType(Checkbox), findsNothing);
    expect(tester.getRect(sliders.at(1)).width,
        tester.getRect(sliders.at(0)).width);
  });
}
