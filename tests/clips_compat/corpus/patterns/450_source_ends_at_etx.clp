;; ETX between constructs ends the source; inside a comment it does not.
;; Level: boundary
;; Covers: source-scanner, end-of-source, defrule, comments
(defrule first => (printout t "first" crlf))
; a comment runs past  (this is not a construct)
(defrule second (declare (salience -1)) => (printout t "second" crlf))

(defrule unread (declare (salience -2)) => (printout t "unread" crlf))
