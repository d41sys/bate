-- Shared by the app scripts. Nothing here runs a string: text only ever arrives as `argv`.
on replaceText(s, find, repl)
	set saved to AppleScript's text item delimiters
	set AppleScript's text item delimiters to find
	set parts to text items of s
	set AppleScript's text item delimiters to repl
	set s to parts as text
	set AppleScript's text item delimiters to saved
	return s
end replaceText

on splitText(s, sep)
	set saved to AppleScript's text item delimiters
	set AppleScript's text item delimiters to sep
	set parts to text items of s
	set AppleScript's text item delimiters to saved
	return parts
end splitText

on trim(s)
	repeat while s starts with " " or s starts with tab
		if length of s = 1 then return ""
		set s to text 2 thru -1 of s
	end repeat
	repeat while s ends with " " or s ends with tab
		set s to text 1 thru -2 of s
	end repeat
	return s
end trim

on parseDigits(s)
	if length of s is 0 then error "empty digits"
	set n to 0
	repeat with ch in characters of s
		set code to id of (contents of ch)
		if code < 48 or code > 57 then error "non-digit"
		set n to n * 10 + (code - 48)
	end repeat
	return n
end parseDigits

-- "2026-03-01", "2026-03-01T09:00", or "2026-03-01T09:00:00" as a local date; built from its
-- numbers, never parsed by the locale. Rejects timezone offsets, truncated times, and out-of-range
-- calendar dates or clock fields.
on parseDate(s)
	try
		if class of s is not text then error "not text"
		set n to length of s
		if n is not 10 and n is not 16 and n is not 19 then error "bad length"
		-- ASCII separators: '-' (45), 'T' (84), ':' (58)
		if (id of character 5 of s) is not 45 or (id of character 8 of s) is not 45 then error "bad date separator"
		set y to my parseDigits(text 1 thru 4 of s)
		set mo to my parseDigits(text 6 thru 7 of s)
		set da to my parseDigits(text 9 thru 10 of s)
		if y < 1 or y > 9999 or mo < 1 or mo > 12 or da < 1 or da > 31 then error "date out of range"
		set hh to 0
		set mm to 0
		set ss to 0
		if n ≥ 16 then
			if (id of character 11 of s) is not 84 or (id of character 14 of s) is not 58 then error "bad time separator"
			set hh to my parseDigits(text 12 thru 13 of s)
			set mm to my parseDigits(text 15 thru 16 of s)
			if hh > 23 or mm > 59 then error "time out of range"
		end if
		if n is 19 then
			if (id of character 17 of s) is not 58 then error "bad second separator"
			set ss to my parseDigits(text 18 thru 19 of s)
			if ss > 59 then error "second out of range"
		end if
		set d to current date
		set time of d to 0
		set day of d to 1
		set year of d to y
		set month of d to mo
		set day of d to da
		if (year of d is not y) or ((month of d as integer) is not mo) or (day of d is not da) then error "invalid calendar date"
		set time of d to hh * hours + mm * minutes + ss
		return d
	on error
		error "`" & s & "` is not a local date like 2026-03-01 or 2026-03-01T09:00:00 (no timezone offset)"
	end try
end parseDate

on pad(n)
	return text -2 thru -1 of ("0" & n)
end pad

on isoDate(d)
	return (year of d as text) & "-" & pad(month of d as integer) & "-" & pad(day of d) & "T" & pad(hours of d) & ":" & pad(minutes of d) & ":" & pad(seconds of d)
end isoDate

on clip(s, n)
	if length of s > n then return (text 1 thru n of s) & "…"
	return s
end clip

-- One reply line: the fields joined by tabs, with no tab or line break inside a field.
on row(fields)
	if (count of fields) is 0 then return linefeed
	set out to ""
	set firstField to true
	repeat with f in fields
		set v to contents of f
		set t to ""
		if v is not missing value then set t to my replaceText(my replaceText(my replaceText(v as text, tab, " "), return, " "), linefeed, " ")
		if firstField then
			set out to t
			set firstField to false
		else
			set out to out & tab & t
		end if
	end repeat
	return out & linefeed
end row

-- The last line of a list that leaves the rest out, so that it is not taken for all there is.
on cutNote(n)
	return "[only the first " & n & " are listed: there are more]" & linefeed
end cutNote

-- What `mail read` answers. A body that is not given whole says so on the first line, where
-- nothing in the message can put it; the service drafts no reply to it. 15000 characters of four
-- bytes, and the clipped headers, fit the 64 KiB the service keeps of an answer.
on messageText(theSender, theDate, theSubject, theContent)
	set n to length of theContent
	set out to my row({"from", my clip(theSender, 300)}) & my row({"date", theDate}) & my row({"subject", my clip(theSubject, 300)}) & linefeed
	if n ≤ 15000 then return out & theContent
	return "NOT READ WHOLE: only the first 15000 of " & n & " characters follow. Do not draft a reply: tell the person to open the message in Mail." & linefeed & out & my clip(theContent, 15000)
end messageText
