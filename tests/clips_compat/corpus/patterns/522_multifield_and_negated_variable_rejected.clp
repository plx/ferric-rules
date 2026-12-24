; A `~` makes no difference.
(defrule bad
  (f ?f) (a $?r&~?f)
  =>
  (printout t "bad" crlf))
