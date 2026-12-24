; The same holds in a slot.
(deftemplate item (slot color))
(defrule bad
  (item (color ?c&red&~red))
  =>
  (printout t "bad" crlf))
