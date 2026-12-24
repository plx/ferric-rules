; A field is one value or a multifield, not both.
(defrule bad
  (b $?x&1)
  =>
  (printout t "bad" crlf))
