;; Only the redefinition is an error. A salience expression counts as a caller,
;; so the function stays, empty, and its later callers load.
;; Level: interaction
;; Covers: deffunction, salience-expression, compile-time-validation
(deffunction level () 5)
(defrule user (declare (salience (level))) => (printout t "user" crlf))
(deffunction level () (missing))
(deffunction caller () (level))
(defrule show => (printout t "caller=" (caller) crlf))
