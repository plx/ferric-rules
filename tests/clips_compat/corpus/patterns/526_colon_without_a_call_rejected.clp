; A lone `:` in a pattern field must introduce a call.
(defrule bad
  (a : 1)
  =>
  (printout t "bad" crlf))
