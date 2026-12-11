import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/peylor_branding.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('themeModeFromString defaults to dark when unset and preserves explicit modes',
      () {
    expect(MyTheme.themeModeFromString(''), ThemeMode.dark);
    expect(MyTheme.themeModeFromString('dark'), ThemeMode.dark);
    expect(MyTheme.themeModeFromString('light'), ThemeMode.light);
    expect(MyTheme.themeModeFromString('system'), ThemeMode.system);
  });

  testWidgets('PeylorAboutQuote cycles through all 3 Chinese quotes on tap',
      (tester) async {
    expect(PeylorAboutQuote.quoteCount, 3);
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
      find.bySemanticsLabel(
          '在明白有些事没有对错之后，依然坚定地去做自己相信的事，并为之负起责任 — Otto Apocalypse'),
      findsOneWidget,
    );
  });
}
