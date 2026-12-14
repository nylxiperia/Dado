package dado_rt

import (
	"context"
	"fmt"
	"strings"
	"unicode/utf8"
)

func isASCIIString(s string) bool {
	for i := 0; i < len(s); i++ {
		if s[i] >= utf8.RuneSelf {
			return false
		}
	}
	return true
}

func StrLenChars(_ context.Context, text string) int64 {
	return int64(utf8.RuneCountInString(text))
}

func StrLenBytes(_ context.Context, text string) int64 {
	return int64(len(text))
}

func StrSliceChars(_ context.Context, text string, start, end int64) string {
	if isASCIIString(text) {
		n := int64(len(text))
		if start < 0 || end < 0 || start > end || end > n {
			RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] str.slice_chars 区间越界: start=%d, end=%d, len=%d", start, end, n))
		}
		return text[start:end]
	}
	if start < 0 || end < 0 || start > end {
		RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] str.slice_chars 区间越界: start=%d, end=%d, len=%d", start, end, utf8.RuneCountInString(text)))
	}
	var startByte, endByte int
	var cur int64
	foundStart := start == 0
	foundEnd := end == 0
	for byteIdx := 0; byteIdx < len(text); {
		if cur == start {
			startByte = byteIdx
			foundStart = true
		}
		if cur == end {
			endByte = byteIdx
			foundEnd = true
			break
		}
		_, w := utf8.DecodeRuneInString(text[byteIdx:])
		byteIdx += w
		cur++
	}
	if !foundStart && cur == start {
		startByte = len(text)
		foundStart = true
	}
	if !foundEnd && cur == end {
		endByte = len(text)
		foundEnd = true
	}
	if !foundStart || !foundEnd {
		RaiseAbort(fmt.Sprintf("[INDEX_OUT_OF_BOUNDS] str.slice_chars 区间越界: start=%d, end=%d, len=%d", start, end, utf8.RuneCountInString(text)))
	}
	return text[startByte:endByte]
}

func StrFromCode(_ context.Context, code int64) Res[string, CoreFail] {
	if code < 0 || code > utf8.MaxRune || !utf8.ValidRune(rune(code)) {
		return Err[string, CoreFail](MakeFail("INVALID_CODEPOINT", fmt.Sprintf("非法 Unicode 码点: %d", code), None[CoreFail]()))
	}
	return Ok[string, CoreFail](string(rune(code)))
}

func StrCodeAt(_ context.Context, text string, at int64) Opt[int64] {
	if at < 0 {
		return None[int64]()
	}
	if isASCIIString(text) {
		if at >= int64(len(text)) {
			return None[int64]()
		}
		return Some(int64(text[at]))
	}
	var cur int64
	for byteIdx := 0; byteIdx < len(text); {
		r, w := utf8.DecodeRuneInString(text[byteIdx:])
		if cur == at {
			return Some(int64(r))
		}
		byteIdx += w
		cur++
	}
	return None[int64]()
}

func StrJoin(_ context.Context, items List[string], sep string) string {
	es := items.rawElems()
	if len(es) == 0 {
		return ""
	}
	total := len(sep) * (len(es) - 1)
	for _, el := range es {
		total += len(el)
	}
	var sb strings.Builder
	sb.Grow(total)
	for i, el := range es {
		if i > 0 {
			sb.WriteString(sep)
		}
		sb.WriteString(el)
	}
	return sb.String()
}

func StrToLower(_ context.Context, text string) string {
	return strings.ToLower(text)
}

func StrToUpper(_ context.Context, text string) string {
	return strings.ToUpper(text)
}

func StrChars(_ context.Context, text string) List[string] {
	if len(text) == 0 {
		return List[string]{}
	}
	out := make([]string, 0, len(text))
	for i := 0; i < len(text); {
		if text[i] < utf8.RuneSelf {
			out = append(out, text[i:i+1])
			i++
		} else {
			_, w := utf8.DecodeRuneInString(text[i:])
			out = append(out, text[i:i+w])
			i += w
		}
	}
	return NewList(out...)
}
