// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use sheetparts::numfmt::{
    DateSystem, NumKind, builtin, format, format_with, kind_of, writes_number,
};

fn text(code: &str, value: f64) -> String {
    format(code, value).text
}

#[test]
fn percent_0_09_is_9_percent() {
    let f = format("0%", 0.09);
    assert_eq!(f.text, "9%");
    assert_eq!(f.kind, NumKind::Percent);
    assert_eq!(text("0.0 %", 0.09), "9.0 %");
    assert_eq!(text("0.00%", 0.12345), "12.35%");
    assert_eq!(text("0%", -0.5), "-50%");
}

#[test]
fn thousands_and_decimals() {
    assert_eq!(text("#,##0", 1234567.0), "1,234,567");
    assert_eq!(text("#,##0.00", 1234.5), "1,234.50");
    assert_eq!(text("0.00", 3.14259), "3.14");
    assert_eq!(text("0", 2.5), "3");
    assert_eq!(text("0.00", 2.675), "2.68");
    assert_eq!(text("0.00", 0.125), "0.13");
    assert_eq!(text("000", 7.0), "007");
    assert_eq!(text("#,##0", 0.0), "0");
    assert_eq!(text("#.##", 5.0), "5.");
    assert_eq!(text("0.0#", 1.5), "1.5");
    assert_eq!(text("0.0#", 1.25), "1.25");
    assert_eq!(text("?.??", 1.5), "1.5 ");
    assert_eq!(text("#,##0,", 1234567.0), "1,235");
    assert_eq!(text("0.0,,", 2_500_000.0), "2.5");
    assert_eq!(text("#,##0", 999.5), "1,000");
    assert_eq!(text("00-00", 1234.0), "12-34");
    assert_eq!(format("#,##0.00", 1.0).kind, NumKind::Number);
}

#[test]
fn currency_symbol_is_unit() {
    let f = format("\"$\"#,##0.00", 1234.5);
    assert_eq!(f.text, "$1,234.50");
    assert_eq!(f.kind, NumKind::Currency);
    assert_eq!(f.unit.as_deref(), Some("$"));

    let euro = format("#,##0.00\\ [$\u{20ac}-407]", 12.5);
    assert_eq!(euro.text, "12.50 \u{20ac}");
    assert_eq!(euro.unit.as_deref(), Some("\u{20ac}"));
    assert_eq!(euro.kind, NumKind::Currency);

    let pound = format("\"\u{a3}\"#,##0.00", 3.0);
    assert_eq!(pound.unit.as_deref(), Some("\u{a3}"));

    let builtin7 = format(builtin(7).unwrap(), -1234.5);
    assert_eq!(builtin7.text, "($1,234.50)");
    assert_eq!(builtin7.kind, NumKind::Currency);
    assert_eq!(format("[$$-409]#,##0", 5.0).text, "$5");
}

#[test]
fn literal_unit_text() {
    let f = format("0.0\" m\"", 12.34);
    assert_eq!(f.text, "12.3 m");
    assert_eq!(f.unit.as_deref(), Some("m"));
    assert_eq!(f.kind, NumKind::Number);
    let kg = format("0.00 \"kg\"", 2.0);
    assert_eq!(kg.text, "2.00 kg");
    assert_eq!(kg.unit.as_deref(), Some("kg"));
    assert_eq!(format("0.0", 1.0).unit, None);
}

#[test]
fn dates_1900_and_1904() {
    let d = format("yyyy-mm-dd", 45000.0);
    assert_eq!(d.text, "2023-03-15");
    assert_eq!(d.kind, NumKind::Date);
    assert_eq!(text("yyyy-mm-dd", 1.0), "1900-01-01");
    assert_eq!(text("yyyy-mm-dd", 59.0), "1900-02-28");
    assert_eq!(text("yyyy-mm-dd", 60.0), "1900-02-29");
    assert_eq!(text("yyyy-mm-dd", 61.0), "1900-03-01");
    assert_eq!(text("m/d/yyyy", 36526.0), "1/1/2000");
    assert_eq!(
        format_with("yyyy-mm-dd", 0.0, DateSystem::Date1904).text,
        "1904-01-01"
    );
    assert_eq!(
        format_with("yyyy-mm-dd", 43000.0, DateSystem::Date1904).text,
        "2021-09-23"
    );
    assert_eq!(
        text("dddd, mmmm d, yyyy", 45000.0),
        "Wednesday, March 15, 2023"
    );
    assert_eq!(text("ddd mmm yy", 45000.0), "Wed Mar 23");
    assert_eq!(text("d-mmm-yy", 45000.0), "15-Mar-23");

    let t = format("h:mm:ss", 0.75);
    assert_eq!(t.text, "18:00:00");
    assert_eq!(t.kind, NumKind::Time);
    assert_eq!(text("h:mm AM/PM", 0.75), "6:00 PM");
    assert_eq!(text("hh:mm", 45000.5104166667), "12:15");
    assert_eq!(text("yyyy-mm-dd hh:mm", 45000.5), "2023-03-15 12:00");
    assert_eq!(format("yyyy-mm-dd hh:mm", 45000.5).kind, NumKind::Date);
    assert_eq!(text("[h]:mm:ss", 1.5), "36:00:00");
    assert_eq!(text("mm:ss", 0.000694444), "01:00");
    assert_eq!(text("h:mm:ss.00", 0.5000011574), "12:00:00.10");
    assert_eq!(text("yyyy-mm-dd", -1.0), "####");
    assert_eq!(kind_of("d/m/yy;@"), NumKind::Date);
    assert_eq!(kind_of("0.00"), NumKind::Number);
}

#[test]
fn negative_section() {
    assert_eq!(text("0.00;(0.00)", -3.5), "(3.50)");
    assert_eq!(text("0.00;(0.00)", 3.5), "3.50");
    assert_eq!(text("0.00;[Red]-0.00", -3.5), "-3.50");
    assert_eq!(text("0;-0;\"zero\"", 0.0), "zero");
    assert_eq!(text("0;-0;\"zero\"", 5.0), "5");
    assert_eq!(text("#,##0.00", -1234.5), "-1,234.50");
    assert_eq!(text("[>100]\"big\";0", 500.0), "big");
    assert_eq!(text("[>100]\"big\";0", 5.0), "5");
    assert_eq!(text(";;;", 5.0), "");
    assert_eq!(text("#,##0_);(#,##0)", -5.0), "(5)");
}

#[test]
fn general_scientific_fraction_text() {
    assert_eq!(text("General", 5.0), "5");
    assert_eq!(text("General", 0.1 + 0.2), "0.3");
    assert_eq!(text("General", 1234.5678), "1234.5678");
    assert_eq!(text("General", -2.5), "-2.5");
    assert_eq!(text("General", 123456789012.0), "1.23457E+11");
    assert_eq!(format("General", 1.0).kind, NumKind::General);
    assert_eq!(text("0.00E+00", 12345.0), "1.23E+04");
    assert_eq!(text("0.00E+00", 0.00012), "1.20E-04");
    assert_eq!(text("##0.0E+0", 12345.0), "12.3E+3");
    assert_eq!(format("0.00E+00", 1.0).kind, NumKind::Scientific);
    assert_eq!(text("# ?/?", 1.5), "1 1/2");
    assert_eq!(text("# ??/??", 0.3333333), "  1/3 ");
    assert_eq!(text("?/?", 0.5), "1/2");
    assert_eq!(text("# ?/8", 0.5), " 4/8");
    assert_eq!(format("# ?/?", 1.5).kind, NumKind::Fraction);
    assert_eq!(format("@", 5.0).kind, NumKind::Text);
    assert_eq!(text("@", 5.0), "5");
    // Broken codes never panic and fall back to General.
    assert_eq!(text("\"open", 5.0), "open");
    assert_eq!(text("[", 5.0), "");
}

#[test]
fn builtin_table() {
    assert_eq!(builtin(0), Some("General"));
    assert_eq!(builtin(1), Some("0"));
    assert_eq!(builtin(9), Some("0%"));
    assert_eq!(builtin(10), Some("0.00%"));
    assert_eq!(builtin(14), Some("mm-dd-yy"));
    assert_eq!(builtin(49), Some("@"));
    assert_eq!(builtin(23), None);
    assert_eq!(builtin(164), None);
    for id in 0..50 {
        if let Some(code) = builtin(id) {
            // Every built-in code formats without panic.
            let _ = format(code, 1234.5);
            let _ = format(code, -0.5);
        }
    }
}

#[test]
fn hostile_inputs_do_not_panic() {
    for value in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e300,
        -1e300,
        5e-324,
        0.0,
        -0.0,
    ] {
        for code in [
            "General",
            "0.00",
            "#,##0",
            "0%",
            "yyyy-mm-dd",
            "h:mm",
            "0.00E+00",
            "# ?/?",
            "@",
            "[h]:mm",
            "0;0;0;@",
        ] {
            let _ = format(code, value);
        }
    }
    for value in [2e11, 3e11, 1e15, 2_958_466.0, -1e12] {
        for code in ["yyyy-mm-dd", "h:mm", "[h]:mm:ss", "mmm d, yyyy h:mm:ss.000"] {
            let _ = format(code, value);
            let _ = format_with(code, value, DateSystem::Date1904);
        }
    }
    assert_eq!(text("yyyy-mm-dd", 2e11), "####");
    assert_eq!(text("h:mm", 3e11), "####");
    // A code over Excel's 255 characters is no format and is not parsed: the General text
    // of the 302-character code below is the proof of that cap. The wall time is only a
    // safety stop (the whole test took 16 ms on 2026-10-27, load average 37).
    let started = std::time::Instant::now();
    let _ = format(&format!("0.{}", "0".repeat(100_000)), 1.5);
    let _ = format(&"#,##0".repeat(50_000), 1.5);
    assert_eq!(text(&format!("0.{}", "0".repeat(300)), 1.5), "1.5");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
    let long = "0".repeat(10_000);
    let _ = format(&long, 1.0);
    let _ = format(&"[".repeat(100), 1.0);
}

#[test]
fn more_cases_checked_by_hand() {
    assert_eq!(text("# ?/?", 2.0), "2    ");
    assert_eq!(text("# ?/?", 0.0), "0    ");
    assert_eq!(text("h:mm AM/PM", 0.5), "12:00 PM");
    assert_eq!(text("h:mm AM/PM", 0.0), "12:00 AM");
    assert_eq!(text("mmm-yy", 45000.0), "Mar-23");
    assert_eq!(text("m/d/yy h:mm", 45000.75), "3/15/23 18:00");
    assert_eq!(text("General", 1e-5), "1E-05");
    assert_eq!(text("General", 0.00012), "0.00012");
    assert_eq!(text("0.000", -0.0004), "-0.000");
    assert_eq!(text("yyyy-mm-dd", 1e9), "####");
    assert_eq!(text("#,##0.0,,\"M\"", 12_345_678.0), "12.3M");
    assert_eq!(text("00.00", 5.5), "05.50");
    assert_eq!(format("\"x\"0", 3.0).unit.as_deref(), Some("x"));
}

#[test]
fn letters_next_to_digit_places_are_text_not_a_date() {
    // Writers other than Excel leave a currency code or a unit unquoted. Its E, D, S, H, M or
    // Y is no date part: a date has no digit places.
    for (code, want, unit) in [
        ("EUR #,##0.00", "EUR 1,234.50", "EUR"),
        ("#,##0.00 USD", "1,234.50 USD", "USD"),
        ("CHF #,##0.00", "CHF 1,234.50", "CHF"),
        ("GBP 0.0", "GBP 1234.5", "GBP"),
        ("0.0 dB", "1234.5 dB", "dB"),
        ("0.0 m/s", "1234.5 m/s", "m/s"),
        ("0 kg", "1235 kg", "kg"),
        ("0 g", "1235 g", "g"),
    ] {
        let f = format(code, 1234.5);
        assert_eq!(f.text, want, "{code}");
        assert_eq!(f.kind, NumKind::Number, "{code}");
        assert_eq!(f.unit.as_deref(), Some(unit), "{code}");
    }
    let general = format("EUR General", 1234.5);
    assert_eq!(general.text, "EUR 1234.5");
    assert_eq!(general.kind, NumKind::General);
    // Each section stands for itself.
    assert_eq!(text("EUR 0.00;-EUR 0.00", -2.0), "-EUR 2.00");
    // An exponent stays an exponent.
    let exp = format("EUR 0.0E+00", 1234.5);
    assert_eq!(exp.text, "EUR 1.2E+03");
    assert_eq!(exp.kind, NumKind::Scientific);
}

#[test]
fn fractions_of_a_second_keep_a_time_a_time() {
    for code in [
        "mm:ss.0",
        "h:mm:ss.000",
        "[s].00",
        "mmss.0",
        "h:mm:ss,00",
        "ss.0#",
    ] {
        assert_eq!(format(code, 0.5).kind, NumKind::Time, "{code}");
    }
    assert_eq!(kind_of("yyyy-mm-dd hh:mm:ss.000"), NumKind::Date);
    // Digit places anywhere else are places of a number.
    assert_eq!(kind_of("s 0.00"), NumKind::Number);
}

#[test]
fn weekday_and_buddhist_year() {
    assert_eq!(text("aaa", 45000.0), "Wed");
    assert_eq!(text("yyyy-mm-dd aaaa", 45000.0), "2023-03-15 Wednesday");
    assert_eq!(text("d/m/bbbb", 45000.0), "15/3/2566");
    assert_eq!(text("bb", 45000.0), "66");
    assert_eq!(text("B1yyyy-mm-dd", 45000.0), "2023-03-15");
    assert_eq!(kind_of("bbbb"), NumKind::Date);
}

#[test]
fn a_code_writes_a_number_or_not() {
    for code in [
        "0",
        "EUR #,##0.00",
        "General",
        "0.0 \"m\"",
        "0%",
        "EUR 0;yyyy",
    ] {
        assert!(writes_number(code), "{code}");
    }
    for code in [
        "yyyy-mm-dd",
        "ss.000",
        "[h]:mm",
        "aaa",
        "bbbb",
        "ggge",
        "@",
        "",
        "\"x\"",
    ] {
        assert!(!writes_number(code), "{code}");
    }
}

/// Codes with digit places and unquoted date letters that are dates, with 45000.5 as they show it.
const DATES_WITH_DIGIT_PLACES: &[(&str, &str)] = &[
    (r"yyyy\-mm\-dd\ hh:mm:ss\.000", "2023-03-15 12:00:00.000"),
    ("yyyy-mm-dd hh:mm:ss\".\"000", "2023-03-15 12:00:00.000"),
    ("yyyy-mm-dd hh:mm:ss.000", "2023-03-15 12:00:00.000"),
    ("yyyy-mm-dd hh:mm:ss 000", "2023-03-15 12:00:00 000"),
    ("dd/mm/yyyy hh:mm:ss,000", "15/03/2023 12:00:00,000"),
    ("hh:mm:ss:000", "12:00:00:000"),
    (r"hh:mm:ss\.000", "12:00:00.000"),
    ("hh:mm:00", "12:00:00"),
    ("yyyy-mm-dd hh:mm:00", "2023-03-15 12:00:00"),
    ("yyyy-mm-dd 00:00:00", "2023-03-15 00:00:00"),
    ("dd/mm/yyyy 00:00", "15/03/2023 00:00"),
    ("dd.mm.yyyy hh:00", "15.03.2023 12:00"),
    ("yyyy-mm-dd General", "2023-03-15 "),
    ("yyyymmddhhmmss000", "20230315120000000"),
    ("yyyy-mm-ddThh:mm:ss.000Z", "2023-03-15T12:00:00.000Z"),
    ("mm/yyyy 0", "03/2023 0"),
    ("yyyy\"-Q\"0", "2023-Q0"),
    ("yyyy.0", "2023.0"),
    ("d\"d\" h\"h\" 0\"m\"", "15d 12h 0m"),
    ("dd hh:mm:ss.0", "15 12:00:00.0"),
    ("hh:00", "12:00"),
    ("h\"h\"00", "12h00"),
    ("hh.00", "12.00"),
    ("ss.00", "00.00"),
];

#[test]
fn whole_date_parts_next_to_digit_places_stay_a_date() {
    for (code, want) in DATES_WITH_DIGIT_PLACES {
        let f = format(code, 45000.5);
        assert_eq!(f.text, *want, "{code}");
        assert!(matches!(f.kind, NumKind::Date | NumKind::Time), "{code}");
        assert!(!writes_number(code), "{code}");
    }
}

/// The digits after the seconds are the fraction, whatever mark the code has before them.
#[test]
fn a_fraction_of_a_second_after_any_mark_is_read() {
    let value = 45000.0 + 3661.234 / 86400.0;
    assert_eq!(text(r"hh:mm:ss\.000", value), "01:01:01.234");
    assert_eq!(text("hh:mm:ss\".\"000", value), "01:01:01.234");
    assert_eq!(text("hh:mm:ss:000", value), "01:01:01:234");
    assert_eq!(text("hh:mm:ss,000", value), "01:01:01,234");
    assert_eq!(text(r"[ss]\.00", 1.5 / 86400.0), "01.50");
}

#[test]
fn a_lone_date_letter_next_to_digit_places_is_a_unit() {
    for (code, want) in [
        ("0 h", "45001 h"),
        ("0.0 m", "45000.5 m"),
        ("m/s 0.0", "m/s 45000.5"),
        ("0.0 m/s", "45000.5 m/s"),
        ("0 mm", "45001 mm"),
        ("0.0 ms", "45000.5 ms"),
        ("DM 0.00", "DM 45000.50"),
        ("DEM 0.00", "DEM 45000.50"),
        ("0 h 00 m", "450 h 01 m"),
        ("0 Std", "45001 Std"),
        ("YTD 0.0", "YTD 45000.5"),
        ("SEK-0.00", "SEK-45000.50"),
        ("0 GB", "45001 GB"),
    ] {
        assert_eq!(text(code, 45000.5), want, "{code}");
        assert!(writes_number(code), "{code}");
    }
}

#[test]
fn a_point_in_a_unit_is_not_the_decimal_point() {
    for (code, want) in [
        ("Rs. #,##0.00", "Rs. 45,000.50"),
        ("Rs.#,##0.00", "Rs.45,000.50"),
        ("Rs.#,##0", "Rs.45,001"),
        ("\"Rs\".0.00", "Rs.45000.50"),
        ("S/. #,##0.00", "S/. 45,000.50"),
        ("Fr. 0.00", "Fr. 45000.50"),
        ("Kr. 0.00", "Kr. 45000.50"),
        ("kr. #,##0.00", "kr. 45,000.50"),
        ("Nr. 0", "Nr. 45001"),
        ("Std. 0", "Std. 45001"),
        ("ca. 0.0 h", "ca. 45000.5 h"),
        ("approx. 0.0 m", "approx. 45000.5 m"),
        ("inkl. MwSt. 0.00", "inkl. MwSt. 45000.50"),
        ("0.0 Std.", "45000.5 Std."),
        ("#,##0 Mio. EUR", "45,001 Mio. EUR"),
        ("0.00 EUR/St.", "45000.50 EUR/St."),
    ] {
        assert_eq!(text(code, 45000.5), want, "{code}");
    }
    // A point between date parts is one of their separators: these are minutes, not the month.
    assert_eq!(text("dd.mm.yyyy hh.mm", 45000.5), "15.03.2023 12.00");
    // A point that touches a digit place is the decimal point.
    assert_eq!(text("0.", 5.0), "5.");
    assert_eq!(text(".00", 0.5), ".50");
    assert_eq!(text(".00", 12.5), "12.50");
    assert_eq!(text("#.#", 12.5), "12.5");
    assert_eq!(text("0. 00", 12.5), "12. 50");
}

#[test]
fn a_comma_in_a_unit_neither_scales_nor_groups() {
    assert_eq!(text("USD, 0.00", 45000.5), "USD, 45000.50");
    assert_eq!(text("0.00 EUR, net", 45000.5), "45000.50 EUR, net");
    assert_eq!(text("0 St., 00", 1234.0), "12 St., 34");
    // After the digit places it scales.
    assert_eq!(text("TEUR #,##0.0,", 45000.5), "TEUR 45.0");
    assert_eq!(text("0.0,,", 2_500_000.0), "2.5");
}

#[test]
fn an_exponent_needs_a_digit_place_before_it() {
    assert_eq!(text("CHE-0.00", 45000.5), "CHE-45000.50");
    assert_eq!(text("Price-0.00", 45000.5), "Price-45000.50");
    assert_eq!(kind_of("CHE-0.00"), NumKind::Number);
    assert_eq!(text("0.00E+00", 45000.5), "4.50E+04");
    assert_eq!(text("0.E+00", 45000.5), "5.E+04");
    assert_eq!(text("0E-0", 0.02), "2E-2");
}

#[test]
fn a_number_written_into_a_code_is_no_digit_place() {
    assert_eq!(text("0.0 l/100km", 1234.56), "1234.6 l/100km");
    assert_eq!(text("0.0 l/100km", 45000.5), "45000.5 l/100km");
    assert_eq!(text("0 PM10", 45000.5), "45001 PM10");
    assert_eq!(text("# ?/100", 1.25), "1 25/100");
    assert_eq!(text("# ??/100", 1.25), "1 25/100");
    assert_eq!(text("# ?/10", 1.5), "1 5/10");
    assert_eq!(text("0/100", 0.25), "25/100");
}

/// After a blank, a hyphen or other text a `0` is a digit place, also behind a digit 1 to 9.
#[test]
fn a_zero_in_a_group_of_digits_is_a_digit_place() {
    for (code, value, want) in [
        ("0 800 000", 45000.5, "0 845 001"),
        ("000-10-0000", 45000.5, "000-14-5001"),
        ("000 100 000", 45000.5, "000 145 001"),
        ("00-10-00", 1234.56, "01-12-35"),
        ("0 10", 45000.5, "4500 11"),
        ("0 x 10", 45000.5, "4500 x 11"),
        ("0\"x\"10", 45000.5, "4500x11"),
    ] {
        assert_eq!(text(code, value), want, "{code}");
        assert!(writes_number(code), "{code}");
    }
}

/// `aaa` is the weekday and `bbbb` the Buddhist year of some locales. Both are ratings and
/// units too.
#[test]
fn aaa_and_bbbb_next_to_digit_places_are_text_without_a_date() {
    for (code, want) in [
        ("AAA 0.00%", "AAA 4500050.00%"),
        ("0 AAA", "45001 AAA"),
        ("AAA+ 0.0%", "AAA+ 4500050.0%"),
        ("AAA 0.0", "AAA 45000.5"),
        ("AAAA 0", "AAAA 45001"),
        ("0 bbbb", "45001 bbbb"),
        ("BBBB 0.00", "BBBB 45000.50"),
    ] {
        assert_eq!(text(code, 45000.5), want, "{code}");
        assert!(writes_number(code), "{code}");
    }
    for (code, want) in [
        ("aaa", "Wed"),
        ("aaaa", "Wednesday"),
        ("yyyy-mm-dd aaa", "2023-03-15 Wed"),
        ("aaa yyyy-mm-dd 00:00", "Wed 2023-03-15 00:00"),
        ("yyyy/m/d(aaa)", "2023/3/15(Wed)"),
        ("bbbb", "2566"),
        ("dd/mm/bbbb 00:00", "15/03/2566 00:00"),
    ] {
        assert_eq!(text(code, 45000.5), want, "{code}");
        assert!(!writes_number(code), "{code}");
    }
}

#[test]
fn three_or_more_m_are_the_month_also_next_to_a_time() {
    for (code, want) in [
        ("hh, mmm d", "02, Mar 15"),
        ("hh. mmmm yyyy", "02. March 2023"),
        ("h. mmm", "2. Mar"),
        ("mmm. ss", "Mar. 47"),
        ("hh mmm", "02 Mar"),
        ("hh:mmm", "02:Mar"),
        // One or two are the minutes.
        ("hh, mm", "02, 57"),
        ("h.m", "2.57"),
        ("mm. ss", "57. 47"),
    ] {
        assert_eq!(text(code, 45000.123456), want, "{code}");
        assert!(!writes_number(code), "{code}");
    }
}

#[test]
fn full_hours_without_a_colon_stay_a_time() {
    for (code, want) in [
        ("h.0", "12.0"),
        ("h.00", "12.00"),
        ("h.000", "12.000"),
        ("hh.00", "12.00"),
        ("hh00", "1200"),
        ("hh 00", "12 00"),
    ] {
        assert_eq!(text(code, 45000.5), want, "{code}");
        assert!(!writes_number(code), "{code}");
    }
}

/// Codes that 0.2.0 read as dates and that are numbers with a unit now: decided, since the same
/// codes are written for units and nothing in them tells the two apart.
#[test]
fn a_lone_part_before_other_digit_places_is_a_unit_by_decision() {
    for (code, want) in [
        ("ss 000", "ss 45001"),
        ("ss 00", "ss 45001"),
        ("m.00", "m45000.50"),
        ("mm.00", "mm45000.50"),
        ("dd00", "dd45001"),
        ("mm00", "mm45001"),
        ("ss00", "ss45001"),
        ("h 00", "h 45001"),
        ("hh 0", "hh 45001"),
        ("hh 000", "hh 45001"),
        ("hh 00.0", "hh 45000.5"),
        ("hh ##", "hh 45001"),
        ("h.##", "h45000.5"),
        ("d. 0", "d. 45001"),
    ] {
        assert_eq!(text(code, 45000.5), want, "{code}");
        assert!(writes_number(code), "{code}");
    }
}
