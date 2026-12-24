; An `exists` inside another group calls the function until it has a match, and
; again when that match goes away.
(deffunction above (?rule ?v ?m)
  (printout t ?rule " " ?v crlf)
  (> ?v ?m))
(deffacts d (limit 10) (on))
(defrule none (declare (salience 3))
  (limit ?m) (not (and (on) (exists (reading ?v&:(above none ?v ?m))))) =>
  (printout t "fire none" crlf))
(defrule some (declare (salience 2))
  (limit ?m) (exists (on) (exists (reading ?v&:(above some ?v ?m)))) =>
  (printout t "fire some" crlf))
(defrule none-for-all (declare (salience 1))
  (forall (limit ?m) (not (reading ?v&:(above all ?v ?m)))) =>
  (printout t "fire none for all" crlf))
