; `progn$` without a loop variable runs its body once per field, in rules,
; callables, expressions and conditions.
(defglobal ?*list* = (create$ 1 2 3))
(deffunction early ($?list) (progn$ ?list (printout t "x") (if (> (length$ ?list) 1) then (return 4))))
(deffunction count ($?list) (bind ?n 0) (progn$ $?list (bind ?n (+ ?n 1))))
(deffacts d (list a b) (list))
(defrule condition (declare (salience 5)) (list $?l) (test (progn$ ?l TRUE)) => (printout t "condition " ?l crlf))
(defrule r (list ? $?rest) (list $?l&:(> (length$ ?l) 1)) =>
  (progn$ ?l (printout t "y"))
  (progn$ (create$ 1 2 3) (printout t "z"))
  (progn$ ?*list* do (printout t "g"))
  (printout t crlf)
  (progn$ (?a ?l) (progn$ ?l (printout t ?a ?a-index " ")))
  (printout t crlf)
  (progn$ ?l (printout t "once" crlf) (break))
  (progn$ ?l)
  (progn$ (create$) (printout t "unexpected" crlf))
  (printout t (progn$ (create$) 5) " " (progn$ ?l) " " (progn$ ?l 7) " " (progn$ ?l (bind ?z 8) ?z) crlf)
  (printout t (early a b) " " (count a b c) " " (count) crlf))
