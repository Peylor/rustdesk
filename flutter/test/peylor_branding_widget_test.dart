import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/peylor_branding.dart';
import 'package:flutter_hbb/models/state_model.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('themeModeFromString defaults to dark when unset and preserves explicit modes',
      () {
    expect(MyTheme.themeModeFromString(''), ThemeMode.dark);
    expect(MyTheme.themeModeFromString('dark'), ThemeMode.dark);
    expect(MyTheme.themeModeFromString('light'), ThemeMode.light);
    expect(MyTheme.themeModeFromString('system'), ThemeMode.system);
  });

  testWidgets('PeylorAboutQuote cycles through all 4 Chinese quotes on tap',
      (tester) async {
    expect(PeylorAboutQuote.quoteCount, 4);
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: PeylorAboutQuote(
            isChinese: true,
            quoteIndexOverride: 0,
          ),
        ),
      ),
    );

    expect(
      find.bySemanticsLabel(
          '知识的开放共享，正是科学与魔法的分界 — Linus Torvalds'),
      findsWidgets,
    );

    await tester.tap(find.byType(PeylorAboutQuote));
    await tester.pumpAndSettle();
    expect(
      find.bySemanticsLabel(
          '你可以拿它做任何事，只需把你的改进回馈回来 — Linus Torvalds'),
      findsWidgets,
    );

    await tester.tap(find.byType(PeylorAboutQuote));
    await tester.pumpAndSettle();
    expect(
      find.bySemanticsLabel(
          '在明白有些事没有对错之后，依然坚定地去做自己相信的事，并为之负起责任 — Otto Apocalypse'),
      findsWidgets,
    );

    await tester.tap(find.byType(PeylorAboutQuote));
    await tester.pumpAndSettle();
    expect(
      find.bySemanticsLabel('大道之行也，天下为公 — 《礼记·礼运》'),
      findsWidgets,
    );

    await tester.tap(find.byType(PeylorAboutQuote));
    await tester.pumpAndSettle();
    expect(
      find.bySemanticsLabel(
          '知识的开放共享，正是科学与魔法的分界 — Linus Torvalds'),
      findsWidgets,
    );
  });

  testWidgets('PeylorAboutQuote renders English motto for non-Chinese locales',
      (tester) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: PeylorAboutQuote(isChinese: false),
        ),
      ),
    );

    expect(
      find.bySemanticsLabel('If I just wait, nothing will happen'),
      findsOneWidget,
    );
  });

  testWidgets(
      'PeylorAboutQuote handles negative/out-of-range index and narrow width without overflow',
      (tester) async {
    await tester.pumpWidget(
      const MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 200,
            child: PeylorAboutQuote(
              isChinese: true,
              quoteIndexOverride: -1,
            ),
          ),
        ),
      ),
    );

    expect(tester.takeException(), isNull);
    expect(
      find.bySemanticsLabel('大道之行也，天下为公 — 《礼记·礼运》'),
      findsOneWidget,
    );
  });

  testWidgets('assets/icon.svg loads and renders Peylor icon cleanly via flutter_svg',
      (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Center(
            child: SvgPicture.asset('assets/icon.svg', width: 32, height: 32),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(find.byType(SvgPicture), findsOneWidget);
  });

  test('checkUpdate clears updateUrl and stays disabled', () {
    stateGlobal.updateUrl.value =
        'https://github.com/rustdesk/rustdesk/releases/tag/1.5.5';
    checkUpdate();
    expect(stateGlobal.updateUrl.value, isEmpty);
  });
}
