; The rules that match without a fact are matched one after the other. An error
; there leaves no fact at all, and no later deffunction call runs.
(defglobal ?*limit* = x)
(deffunction say (?tag) (printout t "say " ?tag crlf) TRUE)
(defrule absent (declare (salience -1)) (not (zz)) => (printout t "absent" crlf))
(defrule older => (printout t "older" crlf))
(defrule called (test (say called)) => (printout t "called" crlf))
(deffacts d (a 1))
