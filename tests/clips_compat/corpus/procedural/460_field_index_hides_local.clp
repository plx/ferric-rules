; In a loop over ?x, a read of ?x-index is the loop's index, and a bind of it
; sets the local that a read after the loop finds.
(deftemplate p (slot n))
(deffacts d (p (n 3)) (k 9))
(defrule bind-in-loop (declare (salience 9)) =>
  (progn$ (?x (create$ a b)) (bind ?x-index 7) (printout t ?x-index " "))
  (printout t ?x-index crlf))
(defrule bind-before-loop (declare (salience 8)) (k ?x-index) =>
  (foreach ?x (create$ a b)
    (printout t ?x-index " ")
    (bind ?x-index (+ ?x-index 10))
    (if (= ?x-index 2) then (break)))
  (printout t ?x-index crlf))
(defrule nested-field (declare (salience 7)) =>
  (progn$ (?x (create$ a b))
    (progn$ (?x (create$ c d)) (bind ?x-index 7) (printout t ?x ?x-index " "))
    (printout t ?x ?x-index " "))
  (printout t ?x-index crlf))
(defrule nested-forms (declare (salience 6)) =>
  (progn$ (?x (create$ a b))
    (bind ?x-index 7)
    (loop-for-count (?x-index 5 6) (printout t ?x-index " "))
    (do-for-all-facts ((?x-index p)) TRUE (printout t ?x-index:n " "))
    (printout t (+ ?x-index 0) " "))
  (printout t ?x-index crlf))
(defrule unbound-in-loop (declare (salience 5)) =>
  (bind ?x-index 3)
  (progn$ (?x (create$)) (bind ?x-index 8))
  (printout t ?x-index " ")
  (bind ?v (progn$ (?x (create$ a b)) (bind ?x-index) ?x-index))
  (printout t ?v crlf))
(deffunction in-function ()
  (progn$ (?x (create$ a b)) (bind ?x-index 7) (printout t ?x-index " "))
  ?x-index)
(defrule call (declare (salience 4)) => (printout t (in-function) crlf))
