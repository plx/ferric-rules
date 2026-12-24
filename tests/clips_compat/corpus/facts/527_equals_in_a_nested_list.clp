; A list in an ordered fact is a call, whose argument can be the symbol `=`. The
; same list in a template fact is a slot, in which `=` introduces a call.
(deftemplate item (slot count))

(deffunction count ($?all)
  (length$ ?all))

(deffacts seed
  (ordered (count =(+ 1 2)) (str-cat = (+ 1 2)))
  (item (count =(+ 1 2))))

(defrule show
  (ordered ?n ?text)
  (item (count ?count))
  =>
  (assert (again (count =(+ 1 2) x)) (item (count =(+ 4 5))))
  (printout t ?n " " ?text " " ?count crlf))

(defrule show-again
  (again ?n)
  (item (count ?count&~3))
  =>
  (printout t ?n " " ?count crlf))
