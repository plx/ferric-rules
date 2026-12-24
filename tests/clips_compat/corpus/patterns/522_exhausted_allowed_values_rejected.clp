; The slot allows no other value.
(deftemplate item (slot color (type SYMBOL) (allowed-symbols red blue)))
(defrule bad
  (item (color ~red&~blue))
  =>
  (printout t "bad" crlf))
